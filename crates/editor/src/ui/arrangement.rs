use super::draft_windows::Follower;
use super::*;
use crate::count::count;
use crate::present::Present;
use crate::runtime::{BackgroundSession, DocumentAccess, DocumentContinuation};
use crate::session::arrangement::Change;
use serde_json::Value;
use source_formats::vmf::{format_vec3, parse_vec3};
use std::collections::BTreeSet;

#[derive(Default)]
struct Form {
    token: Option<u64>,
    status: String,
    props: Vec<Value>,
    fixed: BTreeSet<u32>,
    skip: BTreeSet<u32>,
}

fn id(prop: &Value) -> u32 {
    prop["entity"].as_u64().expect("prop ID") as u32
}

fn fixed_only(prop: &Value) -> bool {
    prop["fixed_only"]
        .as_bool()
        .expect("simulation eligibility")
}

fn rows<T: Clone + 'static>(items: impl Iterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items.collect::<Vec<_>>()))
}

impl Form {
    fn checked(&self) -> BTreeSet<u32> {
        self.props
            .iter()
            .filter(|p| p["changed"] == true && !self.skip.contains(&id(p)))
            .map(id)
            .collect()
    }

    fn show_checks(&self, window: &ArrangementWindow) {
        let checked = self.checked();
        window.set_fixed(rows(self.props.iter().map(|p| self.fixed.contains(&id(p)))));
        window.set_bake(rows(self.props.iter().map(|p| checked.contains(&id(p)))));
        window.set_can_bake(!checked.is_empty());
        window.set_can_simulate(self.fixed.len() < self.props.len());
    }

    fn show_body(&self, window: &ArrangementWindow, index: i32) {
        let Some(prop) = self.props.get(window.get_current() as usize) else {
            return;
        };
        let Some(body) = prop["parts"].get(index as usize) else {
            return;
        };
        let angles = std::array::from_fn(|axis| body["angles"][axis].as_f64().expect("body angle"));
        window.set_body_index(index);
        window.set_angles(format_vec3(DVec3::from_array(angles)).into());
    }

    fn show_prop(&self, window: &ArrangementWindow, index: i32, body: i32) {
        let Some(prop) = self.props.get(index as usize) else {
            return;
        };
        let parts = prop["parts"].as_array().expect("physics bodies");
        window.set_current(index);
        window.set_bodies(rows(parts.iter().map(|part| {
            format!(
                "{}   ·   {}",
                part["body"],
                part["name"].as_str().expect("body name")
            )
            .into()
        })));
        self.show_body(window, body);
    }

    fn refresh(&mut self, window: &ArrangementWindow, session: &Session) {
        let mut state = session.arrangement();
        let status = state["state"].as_str().expect("arrangement status");
        let token = state["token"]
            .as_str()
            .map(|s| s.parse().expect("arrangement token"));
        if token.is_none() {
            window.set_selection(
                count(
                    session.selection().len(),
                    "selected object",
                    "selected objects",
                )
                .into(),
            );
        }
        if self.status == status && self.token == token {
            return;
        }
        self.status = status.into();
        self.token = token;
        window.set_active(token.is_some());
        window.set_busy(status == "working");
        window.set_ready(status == "ready");
        if let Some(message) = state["error"].as_str() {
            window.set_message(message.into());
        }
        if status == "working" {
            return;
        }
        if token.is_none() {
            self.props.clear();
            self.fixed.clear();
            self.skip.clear();
            window.set_names(ModelRc::default());
            return;
        }
        let props = state["props"].as_array_mut().expect("prepared props");
        let current = window.get_current() as usize;
        let previous = self.props.get(current).map(id);
        self.props = std::mem::take(props);
        let same = self.props.get(current).map(id) == previous;
        if !same {
            self.fixed.clear();
            self.skip.clear();
        }
        self.fixed
            .extend(self.props.iter().filter(|p| fixed_only(p)).map(id));
        window.set_fixed_only(rows(self.props.iter().map(fixed_only)));
        let supports = state["supports"].as_u64().expect("support count") as usize;
        window.set_selection(
            format!(
                "{}   ·   {}   ·   {} preview",
                count(self.props.len(), "prop", "props"),
                count(supports, "support brush", "support brushes"),
                state["owner"].as_str().expect("owner")
            )
            .into(),
        );
        window.set_names(rows(self.props.iter().map(|prop| {
            let path = prop["model"].as_str().expect("model path");
            let label = path.rsplit('/').next().expect("model file");
            let mode = if fixed_only(prop) {
                "   ·   Manual pose"
            } else {
                ""
            };
            format!("entity:{}{mode}   ·   {label}", id(prop)).into()
        })));
        window.set_changed_props(rows(self.props.iter().map(|p| p["changed"] == true)));
        self.show_checks(window);
        let (index, body) = if same {
            (current as i32, window.get_body_index())
        } else {
            (0, 0)
        };
        self.show_prop(window, index, body);
    }
}

pub(super) struct Controller {
    pub window: ArrangementWindow,
    pub(super) follower: Follower,
    form: Rc<RefCell<Form>>,
    _timer: slint::Timer,
}

impl Controller {
    pub fn new(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let window = ArrangementWindow::new()?;
        let form = Rc::new(RefCell::new(Form::default()));
        let target = access.downgrade();
        let handler =
            |action: fn(&ArrangementWindow, &Form, &SharedSession) -> Result<(), String>| {
                let (weak, form, target) = (window.as_weak(), form.clone(), target.clone());
                move || {
                    let Some(window) = weak.upgrade() else { return };
                    window.set_message("".into());
                    let result = target.upgrade().and_then(|access| {
                        access.with_shared(|shared| action(&window, &form.borrow(), shared))
                    });
                    refresh(&target, &form, &window);
                    if let Err(error) = result {
                        window.set_message(error.into());
                    }
                }
            };
        window.on_prepare(handler(|window, _, shared| {
            run(window, shared, None, Change::Prepare)
        }));
        window.on_simulate(handler(|window, form, shared| {
            let seconds = window
                .get_seconds()
                .trim()
                .parse()
                .map_err(|_| "Enter a duration in seconds")?;
            run(
                window,
                shared,
                form.token,
                Change::Simulate {
                    seconds,
                    fixed: form.fixed.clone(),
                },
            )
        }));
        window.on_pose(handler(|window, form, shared| {
            let prop = form
                .props
                .get(window.get_current() as usize)
                .ok_or("Choose a prop")?;
            let angles = parse_vec3(window.get_angles().as_str())
                .ok_or("Enter pitch, yaw and roll in degrees")?;
            run(
                window,
                shared,
                form.token,
                Change::Pose {
                    entity: id(prop),
                    body: window.get_body_index() as usize,
                    angles,
                },
            )
        }));
        window.on_apply(handler(|window, form, shared| {
            lock(shared).bake_arrangement(
                Actor::User,
                form.token.ok_or("Prepare a selection")?,
                form.checked(),
            )?;
            window.hide().map_err(|e| e.to_string())
        }));
        window.on_discard(handler(|window, form, shared| {
            if let Some(token) = form.token {
                lock(shared).cancel_arrangement(Actor::User, token)?;
            }
            window.hide().map_err(|e| e.to_string())
        }));
        window.on_choose_prop({
            let (weak, form) = (window.as_weak(), form.clone());
            move |index| {
                if let Some(window) = weak.upgrade() {
                    form.borrow().show_prop(&window, index, 0);
                }
            }
        });
        window.on_choose_body({
            let (weak, form) = (window.as_weak(), form.clone());
            move |index| {
                if let Some(window) = weak.upgrade() {
                    form.borrow().show_body(&window, index);
                }
            }
        });
        window.on_mark({
            let (weak, form) = (window.as_weak(), form.clone());
            move |index, bake, checked| {
                let Some(window) = weak.upgrade() else { return };
                let mut f = form.borrow_mut();
                let Some(entity) = f.props.get(index as usize).map(id) else {
                    return;
                };
                let set = if bake { &mut f.skip } else { &mut f.fixed };
                if checked != bake {
                    set.insert(entity);
                } else {
                    set.remove(&entity);
                }
                f.show_checks(&window);
            }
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
        let follower: Rc<dyn Fn()> = Rc::new({
            let (weak, form) = (window.as_weak(), form.clone());
            move || {
                if let Some(window) = weak.upgrade().filter(|window| window.window().is_visible()) {
                    refresh(&target, &form, &window);
                }
            }
        });
        let timer = slint::Timer::default();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(300), {
            let follower = follower.clone();
            move || follower()
        });
        Ok(Self {
            follower: Follower::new(&window, &["arrangement"], follower),
            window,
            form,
            _timer: timer,
        })
    }

    pub fn show(&self, session: &Session) -> Result<(), slint::PlatformError> {
        self.window.set_message("".into());
        self.form.borrow_mut().refresh(&self.window, session);
        self.window.show_in_front()
    }
}

fn refresh(target: &DocumentContinuation, form: &RefCell<Form>, window: &ArrangementWindow) {
    if let Err(error) = target.upgrade().and_then(|a| {
        a.with_session(|session| {
            form.borrow_mut().refresh(window, session);
            Ok(())
        })
    }) {
        window.set_message(error.into());
    }
}

fn run(
    window: &ArrangementWindow,
    shared: &SharedSession,
    token: Option<u64>,
    change: Change,
) -> Result<(), String> {
    let request = lock(shared).start_arrangement(Actor::User, token, change)?;
    let token = request.token();
    let worker = shared.clone();
    let weak = window.as_weak();
    std::thread::Builder::new()
        .name("arrange-physics".into())
        .spawn(move || {
            let done = request.run();
            let result = BackgroundSession::lock(&worker).finish_arrangement(done);
            if let Err(error) = result {
                let _ = weak.upgrade_in_event_loop(move |window| window.set_message(error.into()));
            }
        })
        .map_err(|e| {
            lock(shared).fail_arrangement(token);
            format!("Cannot start the physics worker: {e}")
        })?;
    Ok(())
}
