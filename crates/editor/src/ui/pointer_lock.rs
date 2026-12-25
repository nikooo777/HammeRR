use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Mutex, Weak},
    time::{Duration, Instant},
};

use editor_core::shortcuts::{canonical_key, canonical_physical_key};
use i_slint_core::item_tree::ItemWeak;
use i_slint_core::items::{EventResult as KeyResult, KeyEvent, TextInput};
use i_slint_core::window::WindowInner;
use slint::ComponentHandle;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::event::{
    DeviceEvent, DeviceId, ElementState, Ime, MouseButton, Touch, TouchPhase, WindowEvent,
};
use slint::winit_030::winit::event_loop::ActiveEventLoop;
use slint::winit_030::winit::keyboard::{Key, NamedKey, PhysicalKey};
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
use slint::winit_030::winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use slint::winit_030::winit::window::{CursorGrabMode, WindowId};
use slint::winit_030::{CustomApplicationHandler, EventResult, WinitWindowAccessor};

use super::{AssistiveWindow, lock};
use crate::runtime::SharedSession;
use crate::session::Session;
use crate::{AppWindow, MenuPress, shortcut_input::NativeKey};

type Finger = (DeviceId, u64);

const FAR_OUTSIDE: f32 = -1.0e6;

#[derive(Default)]
struct State {
    owner: Option<WindowId>,
    relative: bool,
    delta: (f64, f64),
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static KEYBOARDS: RefCell<HashMap<WindowId, Keyboard>> = RefCell::default();
    static PRESS_CHECKS: RefCell<Vec<Rc<PressCheck>>> = RefCell::default();
    static DIALOGS: RefCell<Vec<Dialog>> = RefCell::default();
    static HANDLED_INPUT: RefCell<Option<Rc<PressCheck>>> = RefCell::default();
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    PointerDown,
    PointerUp,
    PointerLost,
    MiddleDown,
    /// Pastes the selected text into a field.
    MiddleUp,
    /// The pointer or a key takes hold of a slider.
    SliderGrab {
        by_key: bool,
    },
    /// A slider is about to change or keep its value.
    SliderStep {
        by_key: bool,
    },
    /// A box gets another number, step by step or typed.
    NumberChange {
        typed: bool,
    },
    /// An arrow key changes a box or a list, or is still held.
    NumberKey {
        repeat: bool,
    },
    /// A key writes into a text field for a number.
    NumberText {
        /// Something else than typing changed the text since the last key.
        was_replaced: bool,
    },
    /// Another field for a number got the keyboard.
    FieldFocus,
    OtherFinger,
    Enter {
        repeat: bool,
    },
    Space {
        repeat: bool,
    },
    Escape {
        repeat: bool,
    },
    CloseWindow,
    /// Assistive technology activates a control.
    Assistive,
    Typing,
    /// An input method shows text that is not complete yet, or stops that.
    Composition {
        goes_on: bool,
    },
    /// Composed text arrives, but its field was filled anew since it began.
    ComposedForOtherText,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Pass,
    Refuse,
    CancelClick,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Main,
    Dialog(WindowId),
}

struct PressCheck {
    app: slint::Weak<AppWindow>,
    session: Weak<Mutex<Session>>,
    judge: Box<dyn Fn(Place, Press) -> Verdict>,
}

struct Dialog {
    has_id: Box<dyn Fn(WindowId) -> Option<bool>>,
    check: std::rc::Weak<PressCheck>,
}

impl PressCheck {
    fn is_active(&self) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.get_workspace_active())
    }

    fn covers(&self, id: WindowId) -> bool {
        self.is_active()
            && self
                .app
                .upgrade()
                .is_some_and(|app| window_id(app.window()) == Some(id))
    }
}

pub(super) fn window_id(window: &slint::Window) -> Option<WindowId> {
    window.with_winit_window(|window| window.id())
}

fn find_check(accepts: impl Fn(&PressCheck) -> bool) -> Option<Rc<PressCheck>> {
    PRESS_CHECKS.with_borrow(|checks| checks.iter().find(|check| accepts(check)).cloned())
}

/// Controls ask here at the moment they act. Slint can deliver an input later
/// than the window system, after agents were allowed to go on.
fn answer(
    window: &(impl AssistiveWindow + 'static),
    check: &Rc<PressCheck>,
    place: fn(WindowId) -> Place,
) -> impl Fn(Press) -> bool + Clone + 'static {
    let (check, pressed) = (Rc::downgrade(check), window.as_weak());
    let refuses = move |press| {
        let place = place(window_id(pressed.upgrade()?.window())?);
        let check = check.upgrade()?;
        if matches!(press, Press::Assistive) || !is_handling_input(&check) {
            finish_input();
            hold_agents(&check)?;
        }
        Some((check.judge)(place, press) != Verdict::Pass)
    };
    move |press| refuses(press).unwrap_or_default()
}

/// Slint reports keys without a character of their own as private ones.
fn writes(key: &str) -> bool {
    key.chars().next().is_some_and(|key| {
        matches!(key, '\u{8}' | '\u{7f}')
            || !key.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&key)
    })
}

fn check_controls(
    window: &(impl AssistiveWindow + 'static),
    check: &Rc<PressCheck>,
    place: fn(WindowId) -> Place,
) {
    let refuses = answer(window, check, place);
    let (grab, step, change) = (refuses.clone(), refuses.clone(), refuses.clone());
    let (key, write, focus) = (refuses.clone(), refuses.clone(), refuses.clone());
    window.on_assistive_press(move || refuses(Press::Assistive));
    window.on_slider_grab(move |by_key| grab(Press::SliderGrab { by_key }));
    window.on_slider_step(move |by_key| step(Press::SliderStep { by_key }));
    window.on_number_change(move |typed| change(Press::NumberChange { typed }));
    window.on_number_key(move |repeat| key(Press::NumberKey { repeat }));
    window.on_number_text(move |key, was_replaced| {
        writes(&key) && write(Press::NumberText { was_replaced })
    });
    window.on_number_focus(move || {
        focus(Press::FieldFocus);
    });
}

fn assign(dialog: &(impl AssistiveWindow + 'static), check: &Rc<PressCheck>) {
    check_controls(dialog, check, Place::Dialog);
    let window = dialog.as_weak();
    let id = window_id(dialog.window());
    DIALOGS.with_borrow_mut(|dialogs| {
        dialogs.retain(|known| match id {
            Some(id) => (known.has_id)(id) == Some(false),
            None => true,
        });
        dialogs.push(Dialog {
            has_id: Box::new(move |id| Some(window_id(window.upgrade()?.window()) == Some(id))),
            check: Rc::downgrade(check),
        });
    });
}

/// A window belongs to the map whose window opened it. Without input, such as
/// after a file was read, it stays with its map.
pub(crate) fn check_dialog_presses(dialog: &(impl AssistiveWindow + 'static)) {
    let check = HANDLED_INPUT
        .with_borrow(Clone::clone)
        .or_else(|| dialog_check(window_id(dialog.window())?))
        .or_else(|| find_check(PressCheck::is_active));
    if let Some(check) = check {
        assign(dialog, &check);
    }
}

pub(super) fn check_presses_of(dialog: &(impl AssistiveWindow + 'static), session: &SharedSession) {
    let is_owner = |check: &PressCheck| check.session.as_ptr() == std::sync::Arc::as_ptr(session);
    if let Some(check) = find_check(is_owner) {
        assign(dialog, &check);
    }
}

fn dialog_check(id: WindowId) -> Option<Rc<PressCheck>> {
    DIALOGS.with_borrow(|dialogs| {
        let mut newest_first = dialogs.iter().rev();
        newest_first
            .find(|dialog| (dialog.has_id)(id) == Some(true))?
            .check
            .upgrade()
    })
}

fn responsible_check(id: WindowId) -> Option<(Rc<PressCheck>, Place)> {
    if let Some(check) = find_check(|check| check.covers(id)) {
        return Some((check, Place::Main));
    }
    dialog_check(id)
        .or_else(|| find_check(PressCheck::is_active))
        .map(|check| (check, Place::Dialog(id)))
}

pub(super) fn check_presses(
    app: &AppWindow,
    session: &SharedSession,
    judge: impl Fn(Place, Press) -> Verdict + 'static,
) {
    let check = Rc::new(PressCheck {
        app: app.as_weak(),
        session: std::sync::Arc::downgrade(session),
        judge: Box::new(judge),
    });
    check_controls(app, &check, |_| Place::Main);
    PRESS_CHECKS.with_borrow_mut(|checks| {
        checks.retain(|check| check.app.upgrade().is_some());
        checks.push(check);
    });
}

pub(super) fn active_app() -> Option<AppWindow> {
    find_check(PressCheck::is_active)?.app.upgrade()
}

fn finish_input() {
    let Some(check) = HANDLED_INPUT.take() else {
        return;
    };
    if let Some(app) = check.app.upgrade() {
        app.global::<MenuPress>().set_cancelled(false);
    }
    if let Some(session) = check.session.upgrade() {
        lock(&session).set_handling_input(false);
    }
}

fn is_handling_input(check: &Rc<PressCheck>) -> bool {
    HANDLED_INPUT.with_borrow(|handled| {
        handled
            .as_ref()
            .is_some_and(|handled| Rc::ptr_eq(handled, check))
    })
}

/// Agents wait until the input has had its effect.
fn hold_agents(check: &Rc<PressCheck>) -> Option<()> {
    let session = check.session.upgrade()?;
    lock(&session).set_handling_input(true);
    HANDLED_INPUT.set(Some(check.clone()));
    Some(())
}

/// Agents wait while this exists, as they do during a click or key.
pub(super) struct HeldAgents(std::sync::Weak<std::sync::Mutex<Session>>);

impl Drop for HeldAgents {
    fn drop(&mut self) {
        if let Some(session) = self.0.upgrade() {
            lock(&session).set_handling_input(false);
        }
    }
}

/// Nothing to do during a click or key for the same map.
pub(super) fn hold_agents_of(session: &SharedSession) -> Option<HeldAgents> {
    let owner = std::sync::Arc::as_ptr(session);
    let is_held = HANDLED_INPUT.with_borrow(|handled| {
        let check = handled.as_ref();
        check.is_some_and(|check| check.session.as_ptr() == owner)
    });
    if is_held {
        return None;
    }
    lock(session).set_handling_input(true);
    Some(HeldAgents(std::sync::Arc::downgrade(session)))
}

fn begin_input(id: WindowId, event: &WindowEvent) -> Option<(Rc<PressCheck>, Place)> {
    let acts = matches!(
        event,
        WindowEvent::KeyboardInput { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::Touch(_)
            | WindowEvent::Ime(_)
            | WindowEvent::Focused(false)
            | WindowEvent::CloseRequested
    );
    if !acts {
        return None;
    }
    let (check, place) = responsible_check(id)?;
    if matches!(event, WindowEvent::CloseRequested) && place == Place::Main {
        return None;
    }
    hold_agents(&check)?;
    Some((check, place))
}

fn press(event: &WindowEvent) -> Option<Press> {
    match event {
        WindowEvent::MouseInput {
            state,
            button: MouseButton::Left,
            ..
        } => Some(match state {
            ElementState::Pressed => Press::PointerDown,
            ElementState::Released => Press::PointerUp,
        }),
        WindowEvent::MouseInput {
            state,
            button: MouseButton::Middle,
            ..
        } => Some(match state {
            ElementState::Pressed => Press::MiddleDown,
            ElementState::Released => Press::MiddleUp,
        }),
        WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } if event.state == ElementState::Pressed => match event.logical_key {
            Key::Named(NamedKey::Enter) => Some(Press::Enter {
                repeat: event.repeat,
            }),
            Key::Named(NamedKey::Space) => Some(Press::Space {
                repeat: event.repeat,
            }),
            Key::Named(NamedKey::Escape) => Some(Press::Escape {
                repeat: event.repeat,
            }),
            _ => Some(Press::Typing),
        },
        WindowEvent::CloseRequested => Some(Press::CloseWindow),
        WindowEvent::Ime(Ime::Commit(_)) => Some(Press::Typing),
        WindowEvent::Ime(Ime::Preedit(text, _)) => Some(Press::Composition {
            goes_on: !text.is_empty(),
        }),
        WindowEvent::Ime(Ime::Disabled) | WindowEvent::Focused(false) => {
            Some(Press::Composition { goes_on: false })
        }
        _ => None,
    }
}

/// Only the first finger acts, like the left mouse button. With a second one
/// Slint would release and press again for the first.
fn touch_press(first: &mut Option<Finger>, touch: &Touch) -> Option<Press> {
    let finger = (touch.device_id, touch.id);
    if touch.phase == TouchPhase::Started && first.is_none() {
        *first = Some(finger);
        return Some(Press::PointerDown);
    }
    if *first != Some(finger) {
        return Some(Press::OtherFinger);
    }
    match touch.phase {
        TouchPhase::Started | TouchPhase::Moved => None,
        TouchPhase::Ended => {
            *first = None;
            Some(Press::PointerUp)
        }
        TouchPhase::Cancelled => {
            *first = None;
            Some(Press::PointerLost)
        }
    }
}

/// The field with the keyboard and its text, without what is being composed.
type FocusedText = (ItemWeak, slint::SharedString);

/// What an input method composes text for.
struct Composition {
    began_with: FocusedText,
    is_over: bool,
    /// When the editor had handled everything that came with its end.
    handled_since: Option<Instant>,
    /// Text that arrived in time was handled when the next events are.
    has_expired: bool,
}

/// How long after its composition the text can arrive on X11.
const COMPOSED_TEXT_DELAY: Duration = Duration::from_millis(100);

/// Other systems send the text together with the end of its composition.
#[cfg(target_os = "linux")]
fn sends_composed_text_later(event_loop: &ActiveEventLoop) -> bool {
    use slint::winit_030::winit::platform::x11::ActiveEventLoopExtX11;
    event_loop.is_x11()
}

#[cfg(not(target_os = "linux"))]
fn sends_composed_text_later(_event_loop: &ActiveEventLoop) -> bool {
    false
}

#[derive(Default)]
struct Keyboard {
    pending: Option<NativeKey>,
    pressed: HashSet<String>,
    released: HashSet<String>,
    focused: bool,
    shift: bool,
    composing: bool,
    composition: Option<Composition>,
    reset: bool,
    cancel_prefix: bool,
    mouse_buttons: HashSet<MouseButton>,
    touches: HashSet<u64>,
    first_finger: Option<Finger>,
    pointer: Option<PhysicalPosition<f64>>,
}

impl Keyboard {
    /// What composed text that arrives now was meant for.
    fn follow_composition(
        &mut self,
        event: &WindowEvent,
        composed_text_comes_later: bool,
        focused: impl FnOnce() -> Option<FocusedText>,
    ) -> Option<FocusedText> {
        let is_over = self.composition.as_ref().is_none_or(|it| it.is_over);
        match event {
            WindowEvent::Ime(Ime::Preedit(text, _)) if !text.is_empty() => {
                if is_over {
                    self.composition = focused().map(|began_with| Composition {
                        began_with,
                        is_over: false,
                        handled_since: None,
                        has_expired: false,
                    });
                }
            }
            WindowEvent::Ime(Ime::Preedit(..)) if is_over && !composed_text_comes_later => {
                self.composition = None;
            }
            WindowEvent::Ime(Ime::Preedit(..)) => {
                if let Some(composition) = &mut self.composition {
                    composition.is_over = true;
                }
            }
            WindowEvent::Ime(Ime::Commit(_)) => {
                return self.composition.take().map(|it| it.began_with);
            }
            WindowEvent::Ime(Ime::Disabled) | WindowEvent::Focused(false) => {
                self.composition = None;
            }
            WindowEvent::KeyboardInput { event, .. } if is_over && event.state.is_pressed() => {
                self.composition = None;
            }
            WindowEvent::MouseInput { state, .. } if is_over && state.is_pressed() => {
                self.composition = None;
            }
            _ => {}
        }
        None
    }

    fn events_are_handled(&mut self, composed_text_comes_later: bool) {
        let Some(composition) = self.composition.as_mut().filter(|it| it.is_over) else {
            return;
        };
        if composition.has_expired || !composed_text_comes_later {
            self.composition = None;
            return;
        }
        let since = composition.handled_since.get_or_insert_with(Instant::now);
        composition.has_expired = since.elapsed() >= COMPOSED_TEXT_DELAY;
    }

    fn retire_pending(&mut self) {
        if self
            .pending
            .take()
            .is_some_and(|event| event.down && !event.synthetic && !event.is_modifier())
        {
            self.cancel_prefix = true;
        }
    }
}

#[derive(Default)]
pub(super) struct KeyboardFrame {
    pub released: HashSet<String>,
    pub focused: bool,
    pub shift: bool,
    pub composing: bool,
    pub reset: bool,
    pub cancel_prefix: bool,
}

pub(super) struct Handler;

fn forget_finger(window: WindowId) {
    KEYBOARDS.with_borrow_mut(|keyboards| {
        if let Some(keyboard) = keyboards.get_mut(&window) {
            keyboard.first_finger = None;
        }
    });
}

/// Slint delays mouse moves and does not hover for a finger, so the item under
/// a press can differ from the one that it knows.
fn update_hover(window: &slint::Window, event: &WindowEvent) {
    let position = match event {
        WindowEvent::Touch(touch) => Some(touch.location),
        _ => window
            .with_winit_window(|window| window.id())
            .and_then(|id| KEYBOARDS.with_borrow(|keyboards| keyboards.get(&id)?.pointer)),
    };
    if let Some(position) = position {
        let position = position.to_logical::<f32>(f64::from(window.scale_factor()));
        window.dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position: slint::LogicalPosition::new(position.x, position.y),
        });
    }
}

fn focused_text(window: &slint::Window) -> Option<FocusedText> {
    let field = WindowInner::from_pub(window).focus_item.borrow().clone();
    let input = field.upgrade()?.downcast::<TextInput>()?;
    let text = input.as_pin_ref().text();
    Some((field, text))
}

fn writes_text(window: &slint::Window, press: Press) -> bool {
    let focus = WindowInner::from_pub(window).focus_item.borrow().upgrade();
    let Some(input) = focus.and_then(|item| item.downcast::<TextInput>()) else {
        return false;
    };
    match press {
        Press::Space { .. } => true,
        Press::Enter { .. } => !input.as_pin_ref().single_line(),
        _ => false,
    }
}

/// Slint asks a field before each key, but not before text that an input method composed.
fn field_refuses(window: &slint::Window, composed: &str) -> bool {
    let focus = WindowInner::from_pub(window).focus_item.borrow().upgrade();
    let Some(input) = focus.and_then(|item| item.downcast::<TextInput>()) else {
        return false;
    };
    let mut key = KeyEvent::default();
    key.text = composed.into();
    input.as_pin_ref().key_pressed.call(&(key,)) == KeyResult::Accept
}

fn drop_press(window: &slint::Window, event: &WindowEvent) {
    window.dispatch_event(slint::platform::WindowEvent::PointerExited);
    if matches!(event, WindowEvent::Touch(_)) {
        forget_delayed_press(window);
    }
}

/// A scrollable area holds a new touch back and would hand it on with the next
/// release. Setting the content again is the only way to make Slint forget it,
/// but that also closes menus, so an open one gets a release far from its rows.
fn forget_delayed_press(window: &slint::Window) {
    let inner = WindowInner::from_pub(window);
    let Some(content) = inner
        .try_component()
        .filter(|_| inner.active_popups().is_empty())
    else {
        window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
            position: slint::LogicalPosition::new(FAR_OUTSIDE, FAR_OUTSIDE),
            button: slint::platform::PointerEventButton::Left,
        });
        return;
    };
    let focus = inner.focus_item.borrow().clone();
    inner.set_component(&content);
    inner.focus_item.replace(focus);
}

fn restore_lost_focus(window: &slint::Window) {
    let window = WindowInner::from_pub(window);
    let lost = window
        .focus_item
        .borrow()
        .upgrade()
        .is_none_or(|item| !item.is_visible());
    if lost && window.active_popups().is_empty() {
        window.focus_next_item();
    }
}

impl CustomApplicationHandler for Handler {
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        window: Option<&slint::winit_030::winit::window::Window>,
        slint_window: Option<&slint::Window>,
        event: &WindowEvent,
    ) -> EventResult {
        if let (
            Some(slint_window),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            },
        ) = (slint_window, event)
            && event.state == ElementState::Pressed
        {
            restore_lost_focus(slint_window);
        }
        finish_input();
        let check = begin_input(window_id, event);
        let mut composed_for = None;
        let press = KEYBOARDS.with_borrow_mut(|keyboards| {
            if matches!(event, WindowEvent::Destroyed) {
                keyboards.remove(&window_id);
                return None;
            }
            let keyboard = keyboards.entry(window_id).or_insert_with(|| Keyboard {
                focused: window.is_some_and(slint::winit_030::winit::window::Window::has_focus),
                ..Keyboard::default()
            });
            keyboard.retire_pending();
            composed_for =
                keyboard.follow_composition(event, sends_composed_text_later(event_loop), || {
                    slint_window.and_then(focused_text)
                });
            match event {
                WindowEvent::KeyboardInput {
                    event,
                    is_synthetic,
                    ..
                } => {
                    let identity = match event.physical_key {
                        PhysicalKey::Code(code) => Some(format!("{code:?}")),
                        PhysicalKey::Unidentified(_) => None,
                    };
                    let down = event.state == ElementState::Pressed;
                    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                    let logical_key = event.key_without_modifiers();
                    #[cfg(not(any(
                        target_os = "linux",
                        target_os = "windows",
                        target_os = "macos"
                    )))]
                    let logical_key = event.logical_key.clone();
                    let logical = match logical_key {
                        Key::Character(text) => canonical_key(text.as_str()),
                        Key::Named(key) => canonical_key(&format!("{key:?}")),
                        _ => None,
                    };
                    let mut repeat = event.repeat;
                    let dead = matches!(event.logical_key, Key::Dead(_));
                    if dead {
                        keyboard.reset = true;
                    }
                    if !is_synthetic && let Some(identity) = &identity {
                        if down {
                            repeat |= !keyboard.pressed.insert(identity.clone());
                        } else {
                            keyboard.pressed.remove(identity);
                            keyboard.released.insert(identity.clone());
                        }
                    }
                    keyboard.pending = Some(NativeKey {
                        logical,
                        physical: identity.as_deref().and_then(canonical_physical_key),
                        identity,
                        down,
                        repeat,
                        synthetic: *is_synthetic,
                        dead,
                    });
                }
                WindowEvent::ModifiersChanged(modifiers) => {
                    keyboard.shift = modifiers.state().shift_key();
                }
                WindowEvent::CursorMoved { position, .. } => {
                    keyboard.pointer = Some(*position);
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    if *state == ElementState::Pressed {
                        keyboard.mouse_buttons.insert(*button);
                        keyboard.cancel_prefix = true;
                    } else {
                        keyboard.mouse_buttons.remove(button);
                    }
                }
                WindowEvent::Touch(touch) => {
                    match touch.phase {
                        TouchPhase::Started => {
                            keyboard.touches.insert(touch.id);
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled => {
                            keyboard.touches.remove(&touch.id);
                        }
                        TouchPhase::Moved => {}
                    }
                    keyboard.cancel_prefix = true;
                }
                WindowEvent::MouseWheel { .. } => keyboard.cancel_prefix = true,
                WindowEvent::Focused(focused) => {
                    keyboard.focused = *focused;
                    if !*focused {
                        keyboard.pressed.clear();
                        keyboard.released.clear();
                        keyboard.shift = false;
                        keyboard.composing = false;
                        keyboard.reset = true;
                        keyboard.mouse_buttons.clear();
                        keyboard.touches.clear();
                    }
                }
                WindowEvent::CloseRequested => {
                    keyboard.pressed.clear();
                    keyboard.reset = true;
                    keyboard.mouse_buttons.clear();
                    keyboard.touches.clear();
                }
                WindowEvent::Ime(event) => {
                    keyboard.composing = matches!(event, Ime::Preedit(text, _) if !text.is_empty());
                    keyboard.reset = true;
                }
                _ => {}
            }
            if let WindowEvent::Touch(touch) = event {
                touch_press(&mut keyboard.first_finger, touch)
            } else {
                press(event)
            }
        });
        if matches!(press, Some(Press::OtherFinger)) {
            return EventResult::PreventDefault;
        }
        if matches!(press, Some(Press::PointerDown | Press::MiddleUp))
            && check.is_some()
            && let Some(window) = slint_window
        {
            update_hover(window, event);
        }
        let press = press.map(|press| {
            let in_dialog = matches!(check, Some((_, Place::Dialog(_))));
            let types = in_dialog && slint_window.is_some_and(|window| writes_text(window, press));
            if types { Press::Typing } else { press }
        });
        let judge = |press| {
            let check = check.as_ref();
            check.map_or(Verdict::Pass, |(check, place)| (check.judge)(*place, press))
        };
        let verdict = press.map_or(Verdict::Pass, judge);
        let is_for_other_text =
            composed_for.is_some() && slint_window.and_then(focused_text) != composed_for;
        let verdict = match verdict {
            Verdict::Pass if is_for_other_text => judge(Press::ComposedForOtherText),
            verdict => verdict,
        };
        let verdict = match event {
            WindowEvent::Ime(Ime::Commit(text))
                if verdict == Verdict::Pass
                    && slint_window.is_some_and(|window| field_refuses(window, text)) =>
            {
                Verdict::Refuse
            }
            _ => verdict,
        };
        let ends_touch =
            matches!(event, WindowEvent::Touch(touch) if touch.phase != TouchPhase::Started);
        let refused = verdict == Verdict::Refuse && !ends_touch;
        let drops_press = !refused || matches!(press, Some(Press::MiddleUp));
        if verdict != Verdict::Pass
            && drops_press
            && let Some(window) = slint_window
        {
            drop_press(window, event);
        }
        if !refused {
            return EventResult::Propagate;
        }
        if matches!(event, WindowEvent::Touch(_)) {
            forget_finger(window_id);
        }
        EventResult::PreventDefault
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) -> EventResult {
        finish_input();
        let composed_text_comes_later = sends_composed_text_later(event_loop);
        KEYBOARDS.with_borrow_mut(|keyboards| {
            keyboards
                .values_mut()
                .for_each(|keyboard| keyboard.events_are_handled(composed_text_comes_later));
        });
        EventResult::Propagate
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device: DeviceId,
        event: DeviceEvent,
    ) -> EventResult {
        if let DeviceEvent::MouseMotion { delta } = event {
            STATE.with_borrow_mut(|state| {
                if state.relative {
                    state.delta.0 += delta.0;
                    state.delta.1 += delta.1;
                }
            });
        }
        EventResult::Propagate
    }
}

pub(super) fn keyboard_event(app: &AppWindow, down: bool) -> Option<NativeKey> {
    app.window()
        .with_winit_window(|window| {
            KEYBOARDS.with_borrow_mut(|keyboards| {
                keyboards
                    .get_mut(&window.id())?
                    .pending
                    .take()
                    .filter(|event| event.down == down)
            })
        })
        .flatten()
}

pub(super) fn keyboard_frame(app: &AppWindow) -> KeyboardFrame {
    app.window()
        .with_winit_window(|window| {
            KEYBOARDS.with_borrow_mut(|keyboards| {
                let keyboard = keyboards.entry(window.id()).or_insert_with(|| Keyboard {
                    focused: window.has_focus(),
                    ..Keyboard::default()
                });
                keyboard.retire_pending();
                KeyboardFrame {
                    released: std::mem::take(&mut keyboard.released),
                    focused: keyboard.focused,
                    shift: keyboard.shift,
                    composing: keyboard.composing,
                    reset: std::mem::take(&mut keyboard.reset),
                    cancel_prefix: std::mem::take(&mut keyboard.cancel_prefix),
                }
            })
        })
        .unwrap_or_default()
}

pub(super) fn input_held() -> bool {
    let key_held = |keyboard: &Keyboard| !keyboard.pressed.is_empty();
    pointer_held() || KEYBOARDS.with_borrow(|keyboards| keyboards.values().any(key_held))
}

pub(crate) fn pointer_held() -> bool {
    KEYBOARDS.with_borrow(|keyboards| {
        keyboards
            .values()
            .any(|keyboard| !keyboard.mouse_buttons.is_empty() || !keyboard.touches.is_empty())
    })
}

pub(super) fn window_focused(window: &slint::Window) -> bool {
    window
        .with_winit_window(|window| {
            KEYBOARDS.with_borrow(|keyboards| {
                keyboards
                    .get(&window.id())
                    .is_some_and(|keyboard| keyboard.focused)
            })
        })
        .unwrap_or(false)
}

pub(super) fn reset_keyboard(app: &AppWindow) {
    app.window().with_winit_window(|window| {
        KEYBOARDS.with_borrow_mut(|keyboards| {
            if let Some(keyboard) = keyboards.get_mut(&window.id()) {
                keyboard.pending = None;
                keyboard.pressed.clear();
                keyboard.released.clear();
                keyboard.reset = true;
            }
        });
    });
}

pub(super) fn admit_component_change(window: &slint::Window) -> Result<(), String> {
    let busy = window
        .with_winit_window(|window| {
            let keyboard_busy = KEYBOARDS.with_borrow(|keyboards| {
                keyboards.get(&window.id()).is_some_and(|keyboard| {
                    keyboard.composing
                        || !keyboard.mouse_buttons.is_empty()
                        || !keyboard.touches.is_empty()
                })
            });
            keyboard_busy || STATE.with_borrow(|state| state.owner == Some(window.id()))
        })
        .ok_or("The workspace native input state is unavailable")?;
    if busy {
        return Err(
            "Finish pointer input, camera capture or text composition before changing documents"
                .into(),
        );
    }
    Ok(())
}

fn grab(window: &slint::winit_030::winit::window::Window) -> bool {
    window.set_cursor_visible(false);
    if window.set_cursor_grab(CursorGrabMode::Locked).is_ok() {
        return true;
    }
    if window.set_cursor_grab(CursorGrabMode::Confined).is_err() {
        window.set_cursor_visible(true);
    }
    false
}

fn release(window: &slint::winit_030::winit::window::Window) {
    if window.set_cursor_grab(CursorGrabMode::None).is_ok() {
        window.set_cursor_visible(true);
    }
}

/// Keeps the cursor locked and hidden while this window's viewport looks or pans.
pub(super) fn sync(app: &AppWindow, looking: bool) {
    app.window().with_winit_window(|window| {
        let id = window.id();
        STATE.with_borrow_mut(|state| {
            let owned = state.owner == Some(id);
            if looking && !owned {
                state.relative = grab(window);
                state.owner = Some(id);
                state.delta = (0.0, 0.0);
            } else if !looking && owned {
                release(window);
                *state = State::default();
            }
        });
    });
}

/// Whether this window's viewport receives relative motion instead of cursor positions.
pub(super) fn relative(app: &AppWindow) -> bool {
    app.window()
        .with_winit_window(|window| {
            STATE.with_borrow(|state| state.relative && state.owner == Some(window.id()))
        })
        .unwrap_or(false)
}

/// Returns and clears the motion collected for this window since the last call.
pub(super) fn take_delta(app: &AppWindow) -> Option<(f32, f32)> {
    if !relative(app) {
        return None;
    }
    STATE.with_borrow_mut(|state| {
        let delta = std::mem::take(&mut state.delta);
        (delta != (0.0, 0.0)).then_some((delta.0 as f32, delta.1 as f32))
    })
}
