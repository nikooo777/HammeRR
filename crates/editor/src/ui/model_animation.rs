use super::*;
use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::model_animation::Action;
use serde_json::Value;

#[derive(Default)]
struct Form {
    state: Value,
}

impl Form {
    fn update(&mut self, window: &ModelAnimationWindow, state: Value) {
        let status = state["state"].as_str().unwrap_or("idle");
        let active = state["token"].is_string();
        let owned = owns(&state);
        let preview = state["sequence"].as_str().unwrap_or_default();
        let default = state["default_animation"].as_str().unwrap_or_default();
        let sequences_changed = self.state["sequences"] != state["sequences"];
        let changed_target = sequences_changed
            || self.state["owner"] != state["owner"]
            || self.state["entity"] != state["entity"]
            || self.state["model"] != state["model"];
        let changed_preview = self.state["sequence"] != state["sequence"];
        if sequences_changed {
            let names = state["sequences"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(SharedString::from)
                .collect::<Vec<_>>();
            window.set_sequences(ModelRc::new(VecModel::from(names)));
        }
        if changed_target || changed_preview {
            let selected = if preview.is_empty() { default } else { preview };
            let index = window
                .get_sequences()
                .iter()
                .position(|name| name.as_str() == selected);
            window.set_choice(index.map_or(-1, |index| index as i32));
            window.set_time_dirty(false);
        }

        window.set_active(active);
        window.set_owned(owned);
        window.set_editable(active && owned && status != "stale");
        window.set_playing(status == "playing");
        window.set_model_label(
            match (state["entity"].as_u64(), state["model"].as_str()) {
                (Some(id), Some(model)) => format!("entity:{id} · {model}"),
                _ => String::new(),
            }
            .into(),
        );
        window.set_default_animation(default.into());
        window.set_previewed(preview.into());
        window.set_playback_mode(
            if state["duration"] == 0.0 {
                "Single pose"
            } else if state["looping"] == true {
                "Looping"
            } else {
                "Once"
            }
            .into(),
        );

        let seconds = state["seconds"].as_f64().unwrap_or_default();
        let duration = state["duration"].as_f64().unwrap_or_default();
        window.set_duration(duration as f32);
        window.set_time_label(format!("{seconds:.3} / {duration:.3} s").into());
        window.set_cursor(seconds as f32);
        if !window.get_time_dirty() {
            window.set_seek_text(format!("{seconds:.3}").into());
        }
        window.set_status(
            state["error"]
                .as_str()
                .unwrap_or_else(|| {
                    if active && !owned {
                        "This preview is controlled by another actor."
                    } else if status == "stale" {
                        "The model animation preview is stale. Cancel and prepare it again."
                    } else {
                        ""
                    }
                })
                .into(),
        );
        self.state = state;
    }
}

#[derive(Clone, Copy)]
enum Command {
    Prepare,
    Preview,
    PlayPause,
    SeekText,
    Scrub(f32),
    Apply,
    Discard,
    CancelAgent,
}

pub(super) struct Controller {
    pub window: ModelAnimationWindow,
    form: Rc<RefCell<Form>>,
    _timer: slint::Timer,
}

impl Controller {
    pub fn new(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let window = ModelAnimationWindow::new()?;
        let form = Rc::new(RefCell::new(Form::default()));
        let target = access.downgrade();
        let dispatch = Rc::new({
            let (weak, form, target) = (window.as_weak(), form.clone(), target.clone());
            move |command| {
                let Some(window) = weak.upgrade() else { return };
                window.set_message("".into());
                let result = run(&target, &form.borrow().state, &window, command);
                match result {
                    Ok((state, hide)) => {
                        if matches!(command, Command::Scrub(_) | Command::SeekText) {
                            window.set_time_dirty(false);
                        }
                        form.borrow_mut().update(&window, state);
                        if hide && let Err(error) = window.hide() {
                            window.set_message(error.to_string().into());
                        }
                    }
                    Err(error) => {
                        refresh(&target, &form, &window);
                        window.set_message(error.into());
                    }
                }
            }
        });
        let handler = |command| {
            let dispatch = dispatch.clone();
            move || dispatch(command)
        };
        window.on_prepare(handler(Command::Prepare));
        window.on_preview(handler(Command::Preview));
        window.on_play_pause(handler(Command::PlayPause));
        window.on_seek(handler(Command::SeekText));
        window.on_apply(handler(Command::Apply));
        window.on_discard(handler(Command::Discard));
        window.on_cancel_agent(handler(Command::CancelAgent));
        window.on_scrub({
            let dispatch = dispatch.clone();
            move |seconds| dispatch(Command::Scrub(seconds))
        });
        window.window().on_close_requested({
            let weak = window.as_weak();
            move || {
                if let Some(window) = weak.upgrade() {
                    window.invoke_discard();
                }
                slint::CloseRequestResponse::KeepWindowShown
            }
        });
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), {
            let (weak, form) = (window.as_weak(), form.clone());
            move || {
                if let Some(window) = weak.upgrade().filter(|window| window.window().is_visible()) {
                    refresh(&target, &form, &window);
                }
            }
        });
        Ok(Self {
            window,
            form,
            _timer: timer,
        })
    }

    pub fn show(&self, session: &Session) -> Result<(), slint::PlatformError> {
        self.window.set_message("".into());
        self.form
            .borrow_mut()
            .update(&self.window, session.model_animation());
        self.window.show()
    }
}

fn owns(state: &Value) -> bool {
    state["owner"].as_str() == Some(Actor::User.label())
}

fn refresh(target: &DocumentContinuation, form: &RefCell<Form>, window: &ModelAnimationWindow) {
    match target
        .upgrade()
        .and_then(|access| access.with_session(|session| Ok(session.model_animation())))
    {
        Ok(state) => form.borrow_mut().update(window, state),
        Err(error) => window.set_message(error.into()),
    }
}

fn chosen(window: &ModelAnimationWindow) -> Result<String, String> {
    window
        .get_sequences()
        .row_data(window.get_choice() as usize)
        .map(|sequence| sequence.to_string())
        .ok_or_else(|| "Choose a sequence".into())
}

fn require_chosen_preview(window: &ModelAnimationWindow, state: &Value) -> Result<(), String> {
    if state["sequence"].as_str() != Some(chosen(window)?.as_str()) {
        return Err("Preview the chosen sequence before using it".into());
    }
    Ok(())
}

fn seek_seconds(
    window: &ModelAnimationWindow,
    state: &Value,
    command: Command,
) -> Result<f64, String> {
    let duration = state["duration"]
        .as_f64()
        .ok_or("Preview a sequence first")?;
    let seconds = if let Command::Scrub(value) = command {
        if value == duration as f32 {
            duration
        } else {
            f64::from(value)
        }
    } else {
        let text = window.get_seek_text();
        let value = text
            .trim()
            .parse::<f64>()
            .map_err(|_| "Enter a time in seconds")?;
        let displayed_end = (duration * 1_000.0).round() / 1_000.0;
        if value > 0.0 && value == displayed_end {
            duration
        } else {
            value
        }
    };
    if !(0.0..=duration).contains(&seconds) {
        return Err(format!("Enter a time from 0 to {duration:.3} seconds"));
    }
    Ok(seconds)
}

fn run(
    target: &DocumentContinuation,
    shown: &Value,
    window: &ModelAnimationWindow,
    command: Command,
) -> Result<(Value, bool), String> {
    if matches!(command, Command::Discard) && !owns(shown) {
        return Ok((shown.clone(), true));
    }
    let access = target.upgrade()?;
    let current = access.with_session(|session| Ok(session.model_animation()))?;
    let action = if matches!(command, Command::Prepare) {
        if current["state"] != "idle" {
            return Err("Review the current model animation preview first".into());
        }
        Action::Prepare {}
    } else {
        if matches!(command, Command::Discard) && !owns(&current) {
            return Ok((current, true));
        }
        if shown["token"] != current["token"]
            || shown["owner"] != current["owner"]
            || shown["sequence"] != current["sequence"]
        {
            return Err("The model animation preview changed. Review it and try again.".into());
        }
        if !owns(&current) && !matches!(command, Command::CancelAgent) {
            return Err("This preview is controlled by another actor".into());
        }
        let token = current["token"]
            .as_str()
            .ok_or("Prepare a selection first")?
            .to_owned();
        if current["state"] == "stale"
            && !matches!(command, Command::Discard | Command::CancelAgent)
        {
            return Err(
                "The model animation preview is stale. Cancel and prepare it again.".into(),
            );
        }
        match command {
            Command::Preview => Action::Preview {
                token,
                sequence: chosen(window)?,
            },
            Command::PlayPause if shown["state"] == "playing" => {
                if current["state"] != "playing" {
                    return Ok((current, false));
                }
                Action::Pause { token }
            }
            Command::PlayPause if current["state"] == "playing" => {
                return Ok((current, false));
            }
            Command::PlayPause => {
                require_chosen_preview(window, &current)?;
                Action::Play { token }
            }
            Command::SeekText | Command::Scrub(_) => {
                require_chosen_preview(window, &current)?;
                Action::Seek {
                    token,
                    seconds: seek_seconds(window, &current, command)?,
                }
            }
            Command::Apply => {
                require_chosen_preview(window, &current)?;
                Action::Apply { token }
            }
            Command::Discard | Command::CancelAgent => Action::Cancel { token },
            Command::Prepare => unreachable!(),
        }
    };
    let state = access.set_model_animation(Actor::User, action)?;
    Ok((state, matches!(command, Command::Apply | Command::Discard)))
}
