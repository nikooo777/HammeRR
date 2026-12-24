use super::*;
use crate::present::Present;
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
        let changed_preview = self.state["sequence"] != state["sequence"]
            || self.state["transition"] != state["transition"];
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
        let poses_changed = changed_target
            || changed_preview
            || self.state["pose_parameters"] != state["pose_parameters"]
            || self.state["pose_overrides"] != state["pose_overrides"];
        if poses_changed {
            let parameters = state["pose_parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|parameter| {
                    let name = parameter["name"].as_str().unwrap_or_default();
                    let value = pose_number(&parameter["value"]);
                    SharedString::from(format!("{name} · {value}"))
                })
                .collect::<Vec<_>>();
            if changed_target
                || changed_preview
                || window.get_pose_index() as usize >= parameters.len()
            {
                window.set_pose_index(0);
            }
            window.set_pose_parameters(ModelRc::new(VecModel::from(parameters)));
            window.set_pose_overridden(has_overrides(&state));
        }
        if poses_changed || (self.state["token"] != state["token"] && !window.get_pose_dirty()) {
            show_parameter(window, &state);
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
        window.set_transition_ready(state["transition_ready"] == true);
        show_transition(window, &state["transition"], seconds);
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
                        "An agent is controlling this preview."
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

fn show_transition(window: &ModelAnimationWindow, transition: &Value, seconds: f64) {
    let Some(steps) = transition["steps"].as_array() else {
        window.set_transition_route("".into());
        window.set_transition_step("".into());
        return;
    };
    let from = transition["from"].as_str().unwrap_or_default();
    let start = transition["seconds"].as_f64().unwrap_or_default();
    let mut route = format!("{from} at {start:.3} s");
    let mut current = from;
    let mut fade = 0.0;
    for step in steps {
        let name = step["name"].as_str().unwrap_or_default();
        route.push_str(" → ");
        route.push_str(name);
        if step["reverse"] == true {
            route.push_str(" (reverse)");
        }
        if step["start"]
            .as_f64()
            .is_some_and(|start| seconds as f32 >= start as f32)
        {
            current = name;
            fade = step["fade"].as_f64().unwrap_or_default();
        }
    }
    window.set_transition_route(route.into());
    window.set_transition_step(
        if fade > 0.0 {
            format!("Current · {current} · {fade:.3} s fade")
        } else {
            format!("Current · {current} · No fade")
        }
        .into(),
    );
}

fn has_overrides(state: &Value) -> bool {
    state["pose_overrides"]
        .as_object()
        .is_some_and(|values| !values.is_empty())
}

fn pose_number(value: &Value) -> String {
    value
        .as_f64()
        .map_or_else(|| "—".into(), |number| (number as f32).to_string())
}

fn show_parameter(window: &ModelAnimationWindow, state: &Value) {
    window.set_pose_dirty(false);
    window.set_pose_key_index(0);
    let Some(parameter) = state["pose_parameters"].get(window.get_pose_index() as usize) else {
        return;
    };
    let mut keys = vec![SharedString::from("Choose key…")];
    if let Some(values) = parameter["keys"].as_array() {
        keys.extend(
            values
                .iter()
                .map(|key| SharedString::from(pose_number(key))),
        );
    }
    window.set_pose_keys(ModelRc::new(VecModel::from(keys)));
    window.set_pose_text(pose_number(&parameter["value"]).into());
    window.set_pose_range(
        format!(
            "{} to {} · Initial {}",
            pose_number(&parameter["min"]),
            pose_number(&parameter["max"]),
            pose_number(&parameter["initial"]),
        )
        .into(),
    );
}

#[derive(Clone, Copy)]
enum Command {
    Prepare,
    Preview,
    Transition,
    PlayPause,
    SeekText,
    Scrub(f32),
    Pose,
    ResetPose,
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
                        if matches!(
                            command,
                            Command::Preview
                                | Command::Transition
                                | Command::Pose
                                | Command::ResetPose
                        ) {
                            window.set_pose_dirty(false);
                            window.set_time_dirty(false);
                        } else if matches!(command, Command::Scrub(_) | Command::SeekText) {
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
        window.on_start_transition(handler(Command::Transition));
        window.on_play_pause(handler(Command::PlayPause));
        window.on_seek(handler(Command::SeekText));
        window.on_choose_parameter({
            let (weak, form) = (window.as_weak(), form.clone());
            move || {
                if let Some(window) = weak.upgrade() {
                    window.set_message("".into());
                    show_parameter(&window, &form.borrow().state);
                }
            }
        });
        window.on_set_pose(handler(Command::Pose));
        window.on_reset_pose(handler(Command::ResetPose));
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

    pub fn follow(&self, session: &Session) {
        if self.window.window().is_visible() {
            let state = session.model_animation();
            self.form.borrow_mut().update(&self.window, state);
        }
    }

    pub fn show(&self, session: &Session) -> Result<(), slint::PlatformError> {
        self.window.set_message("".into());
        self.form
            .borrow_mut()
            .update(&self.window, session.model_animation());
        self.window.show_in_front()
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

fn pose_values(
    window: &ModelAnimationWindow,
    state: &Value,
) -> Result<BTreeMap<String, f64>, String> {
    let parameter = state["pose_parameters"]
        .get(window.get_pose_index() as usize)
        .ok_or("Choose a pose parameter")?;
    let name = parameter["name"]
        .as_str()
        .ok_or("The selected pose parameter has no name")?;
    let key = window.get_pose_key_index();
    let value = if key > 0 {
        parameter["keys"]
            .get((key - 1) as usize)
            .and_then(Value::as_f64)
            .ok_or("Choose an available pose key")?
    } else {
        window
            .get_pose_text()
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| format!("Enter a finite number for {name}"))?
    };
    let mut values: BTreeMap<String, f64> = serde_json::from_value(state["pose_overrides"].clone())
        .map_err(|error| format!("Cannot read the current pose overrides. {error}"))?;
    values.insert(name.into(), value);
    Ok(values)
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
            return Err("An agent is controlling this preview.".into());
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
            Command::Transition => {
                if window.get_pose_dirty() || has_overrides(&current) {
                    return Err("Reset pose before previewing a transition".into());
                }
                if window.get_time_dirty() {
                    return Err("Seek to the entered time before previewing a transition".into());
                }
                Action::Transition {
                    token,
                    sequence: chosen(window)?,
                }
            }
            Command::PlayPause if shown["state"] == "playing" => {
                if current["state"] != "playing" {
                    return Ok((current, false));
                }
                Action::Pause { token }
            }
            Command::PlayPause if current["state"] == "playing" => {
                return Ok((current, false));
            }
            Command::PlayPause => Action::Play { token },
            Command::SeekText | Command::Scrub(_) => Action::Seek {
                token,
                seconds: seek_seconds(window, &current, command)?,
            },
            Command::Pose | Command::ResetPose => {
                let values = if matches!(command, Command::ResetPose) {
                    BTreeMap::new()
                } else {
                    require_chosen_preview(window, &current)?;
                    pose_values(window, &current)?
                };
                Action::Pose { token, values }
            }
            Command::Apply => {
                require_chosen_preview(window, &current)?;
                if current["transition"].is_object() {
                    return Err("Use Preview before applying Default Animation".into());
                }
                if window.get_pose_dirty() || has_overrides(&current) {
                    return Err("Reset pose before applying Default Animation".into());
                }
                Action::Apply { token }
            }
            Command::Discard | Command::CancelAgent => Action::Cancel { token },
            Command::Prepare => unreachable!(),
        }
    };
    let state = access.set_model_animation(Actor::User, action)?;
    Ok((state, matches!(command, Command::Apply | Command::Discard)))
}
