use std::collections::HashMap;
use std::time::{Duration, Instant};

use editor_core::session::outside_changes::{CHANGED_JUST_NOW, OutsideChanges, REACTION_TIME};
use editor_core::shortcuts::Command;
use slint::winit_030::winit::window::WindowId;
use slint::{ComponentHandle, Model, SharedString};

use super::pointer_lock::{self, Place, Press, Verdict};
use super::{SharedUi, draft_windows, entities, lock};
use crate::shortcut_input::ViewportKey;
use crate::{AppWindow, AssetShelf, DockedTool, MenuPress, SliderDrag};

const TYPING_AFTER_REFUSAL: Duration = Duration::from_secs(1);

#[derive(Default)]
enum Held {
    #[default]
    Free,
    Refused,
    Accepted(OutsideChanges),
}

/// Keystrokes in the same field that follow each other.
struct Typing {
    place: Place,
    before: OutsideChanges,
    last: Instant,
    /// An input method holds text back until it is complete.
    composes: bool,
    /// The text to change was replaced since the first key.
    lost_text: bool,
}

impl Typing {
    fn goes_on(&self) -> bool {
        self.composes || self.last.elapsed() < TYPING_AFTER_REFUSAL
    }
}

/// What keeps changing a value until it is let go.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Hold {
    Pointer,
    SliderKey,
    NumberKey,
}

impl Hold {
    fn of_slider(by_key: bool) -> Self {
        if by_key {
            Self::SliderKey
        } else {
            Self::Pointer
        }
    }
}

/// What a value was changed for when the pointer or a key took hold of it.
struct Grab {
    changes: OutsideChanges,
    /// A slider in the Inspector starts from the value that is shown.
    values: Vec<(SharedString, SharedString)>,
}

#[derive(Default)]
pub(super) struct SeenChanges {
    counted: OutsideChanges,
    /// The same before the newest changes, which nobody could react to yet.
    counted_before: OutsideChanges,
    map: Option<Instant>,
    selection: Option<Instant>,
    clipboard: Option<Instant>,
    drafts: Option<Instant>,
    shown: Option<Instant>,
    in_windows: OutsideChanges,
    windows_followed: Option<Instant>,
    windows_followed_map: Option<Instant>,
    values_in_windows: OutsideChanges,
    in_windows_before: OutsideChanges,
    windows_followed_values: Option<Instant>,
    /// Windows with text that was meant for a draft that is gone.
    replaced_drafts: HashMap<WindowId, Instant>,
    refusal: Option<Instant>,
    pub(super) dialog_refusal: draft_windows::ShownRefusal,
    pointer_press: OutsideChanges,
    completed_press: OutsideChanges,
    held: Held,
    grabs: HashMap<(Place, Hold), Grab>,
    typing: Option<Typing>,
    middle_press: Option<OutsideChanges>,
}

impl SeenChanges {
    pub(super) fn update(&mut self, changes: OutsideChanges) -> bool {
        let now = Instant::now();
        if changes.map != self.counted.map {
            self.map = Some(now);
        }
        if changes.selection != self.counted.selection {
            self.selection = Some(now);
        }
        if changes.clipboard != self.counted.clipboard {
            self.clipboard = Some(now);
        }
        if changes.drafts != self.counted.drafts {
            if !is_within(self.drafts, REACTION_TIME) {
                self.counted_before.drafts = self.counted.drafts;
            }
            self.drafts = Some(now);
        }
        if has_other_values(self.counted, changes) {
            if !is_within(self.shown, REACTION_TIME) {
                self.counted_before.take_values_of(self.counted);
            }
            self.shown = Some(now);
        }
        let acted = changes != self.counted;
        self.counted = changes;
        acted
    }

    pub(super) fn windows_are_behind(&self, now: OutsideChanges) -> bool {
        affects_windows(self.in_windows, now) || self.in_windows.map != now.map
    }

    pub(super) fn windows_follow(&mut self, changes: OutsideChanges) {
        let now = Some(Instant::now());
        if affects_windows(self.in_windows, changes) {
            if !is_within(self.windows_followed, REACTION_TIME) {
                self.in_windows_before.drafts = self.in_windows.drafts;
            }
            self.windows_followed = now;
        }
        if self.in_windows.map != changes.map {
            self.windows_followed_map = now;
        }
        self.in_windows = changes;
    }

    pub(super) fn windows_show_other_values(&self, now: OutsideChanges) -> bool {
        has_other_values(self.values_in_windows, now)
    }

    pub(super) fn windows_follow_values(&mut self, changes: OutsideChanges) {
        if !is_within(self.windows_followed_values, REACTION_TIME) {
            self.in_windows_before
                .take_values_of(self.values_in_windows);
        }
        self.values_in_windows = changes;
        self.windows_followed_values = Some(Instant::now());
    }

    pub(super) fn typed_draft_was_replaced(&mut self, window: WindowId) {
        self.replaced_drafts.insert(window, Instant::now());
    }

    fn pressed(&self) -> Option<OutsideChanges> {
        match self.held {
            Held::Accepted(before) => Some(before),
            Held::Free | Held::Refused => None,
        }
    }

    fn grab(
        &mut self,
        place: Place,
        hold: Hold,
        changes: OutsideChanges,
        values: Vec<(SharedString, SharedString)>,
    ) {
        self.grabs.insert((place, hold), Grab { changes, values });
    }

    /// The values that the user could react to.
    fn values_noticed_in(&self, place: Place) -> OutsideChanges {
        let (mut noticed, drafts, before) = match place {
            Place::Main => (self.counted, self.drafts, self.counted_before),
            Place::Dialog(_) => (
                self.in_windows,
                self.windows_followed,
                self.in_windows_before,
            ),
        };
        let values = match place {
            Place::Main => self.shown,
            Place::Dialog(_) => {
                noticed.take_values_of(self.values_in_windows);
                self.windows_followed_values
            }
        };
        if is_within(drafts, REACTION_TIME) {
            noticed.drafts = before.drafts;
        }
        if is_within(values, REACTION_TIME) {
            noticed.take_values_of(before);
        }
        noticed
    }

    /// Text typed without a pause belongs to what was shown at its start.
    fn typing_began_with(&mut self, place: Place) -> OutsideChanges {
        let ongoing = self
            .typing
            .take()
            .filter(|typing| typing.place == place && typing.goes_on());
        let lost_text = ongoing.as_ref().is_some_and(|typing| typing.lost_text);
        let composes = ongoing.as_ref().is_some_and(|typing| typing.composes);
        let before = ongoing.map_or_else(|| self.values_noticed_in(place), |typing| typing.before);
        self.typing = Some(Typing {
            place,
            before,
            last: Instant::now(),
            composes,
            lost_text,
        });
        before
    }

    /// The complete text arrives after the composition ended, also when that
    /// took long. It belongs to what was shown when the composition began.
    fn composes(&mut self, place: Place, composes: bool) {
        let went_on = self.typing.as_ref().is_some_and(|typing| typing.composes);
        if !composes && !went_on {
            return;
        }
        if composes {
            self.typing_began_with(place);
        }
        if let Some(typing) = &mut self.typing {
            typing.composes = composes;
            typing.last = Instant::now();
        }
        let Place::Dialog(window) = place else {
            return;
        };
        if went_on {
            if let Some(replaced) = self.replaced_drafts.get_mut(&window) {
                *replaced = Instant::now();
            }
        } else {
            self.replaced_drafts
                .retain(|_, replaced| replaced.elapsed() < TYPING_AFTER_REFUSAL);
        }
    }

    fn typing_lost_text(&mut self, was_replaced: bool) -> bool {
        self.typing.as_mut().is_some_and(|typing| {
            typing.lost_text |= was_replaced;
            typing.lost_text
        })
    }

    /// Slint tells about the keyboard late, perhaps after a composition began.
    fn typing_ends(&mut self) {
        self.typing = self.typing.take().filter(|typing| typing.composes);
    }

    /// Text typed without a pause belongs to the draft that was replaced.
    fn still_types_for_replaced_draft(&mut self, window: WindowId) -> bool {
        let Some(moment) = self.replaced_drafts.remove(&window) else {
            return false;
        };
        let still_types = moment.elapsed() < TYPING_AFTER_REFUSAL;
        if still_types {
            self.typed_draft_was_replaced(window);
        }
        still_types
    }
}

fn affects_windows(before: OutsideChanges, now: OutsideChanges) -> bool {
    before.drafts != now.drafts
        || before.instances != now.instances
        || before.selection != now.selection
        || before.clipboard != now.clipboard
}

/// A slider can stand for a setting of a preview or of the build.
fn has_other_values(before: OutsideChanges, now: OutsideChanges) -> bool {
    before.shown != now.shown || before.settings != now.settings
}

fn is_within(moment: Option<Instant>, time: Duration) -> bool {
    moment.is_some_and(|moment| moment.elapsed() < time)
}

fn outside_changes(ui: &SharedUi) -> OutsideChanges {
    lock(&ui.borrow().session).outside_changes()
}

fn has_open_tool(app: &AppWindow) -> bool {
    app.get_docked_tool() != DockedTool::None || app.get_clipping()
}

fn clipboard_changed(before: OutsideChanges, now: OutsideChanges) -> bool {
    before.clipboard != now.clipboard || now.clipboard_is_written
}

fn draft_is_new(seen: &SeenChanges, now: OutsideChanges) -> bool {
    now.drafts != seen.counted.drafts || is_within(seen.drafts, REACTION_TIME)
}

fn acts_too_early(app: &AppWindow, ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let seen = &ui.borrow().seen_changes;
    let tool_changed = now.shown != seen.counted.shown
        || now.map != seen.counted.map
        || draft_is_new(seen, now)
        || is_within(seen.shown, REACTION_TIME);
    now.selection != seen.counted.selection
        || now.clipboard != seen.counted.clipboard
        || now.clipboard_is_written
        || has_other_values(seen.counted, now)
        || is_within(seen.selection, REACTION_TIME)
        || is_within(seen.clipboard, REACTION_TIME)
        || has_open_tool(app) && tool_changed
}

fn refuse(app: &AppWindow) -> bool {
    app.set_message(CHANGED_JUST_NOW.into());
    true
}

pub(super) fn refuses_action(app: &AppWindow, ui: &SharedUi) -> bool {
    acts_too_early(app, ui) && refuse(app)
}

pub(super) fn refuses_command(app: &AppWindow, ui: &SharedUi, command: Command) -> bool {
    match command {
        Command::Undo | Command::Redo => refuses_history(app, ui),
        Command::Copy
        | Command::Cut
        | Command::Paste
        | Command::DeleteSelection
        | Command::DuplicateSelection
        | Command::HideSelectionInEditor => refuses_action(app, ui),
        _ => false,
    }
}

pub(super) fn refuses_history(app: &AppWindow, ui: &SharedUi) -> bool {
    let unseen_edit = outside_changes(ui).map != ui.borrow().seen_changes.counted.map;
    (unseen_edit || acts_too_early(app, ui)) && refuse(app)
}

pub(super) fn refuses_history_click(app: &AppWindow, ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let pressed = std::mem::replace(&mut ui.borrow_mut().seen_changes.completed_press, now);
    pressed.map != now.map && refuse(app) || refuses_history(app, ui)
}

pub(super) fn map_is_new(ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let seen = &ui.borrow().seen_changes;
    now.map != seen.counted.map || is_within(seen.map, REACTION_TIME)
}

pub(super) fn selection_is_new(ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let seen = &ui.borrow().seen_changes;
    now.selection != seen.counted.selection || is_within(seen.selection, REACTION_TIME)
}

pub(super) fn follows_refused_click(ui: &SharedUi, key: &ViewportKey<'_>) -> bool {
    let ui = ui.borrow();
    key.down
        && !key.control
        && !key.alt
        && !key.meta
        && !ui.viewport.looking()
        && is_within(ui.seen_changes.refusal, TYPING_AFTER_REFUSAL)
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    let (weak, owner) = (app.as_weak(), std::rc::Rc::downgrade(ui));
    let session = ui.borrow().session.clone();
    pointer_lock::check_presses(app, &session, move |place, press| {
        let (Some(app), Some(ui)) = (weak.upgrade(), owner.upgrade()) else {
            return Verdict::Pass;
        };
        if ui.try_borrow_mut().is_err() {
            return Verdict::Pass;
        }
        if let Place::Dialog(id) = place {
            return judge_dialog(&app, &ui, id, press);
        }
        let refused = match press {
            Press::PointerDown => refuses_pointer(&app, &ui),
            Press::PointerUp => return judge_release(&app, &ui),
            Press::PointerLost => return drop_press(&app, &ui),
            Press::SliderGrab { by_key } => refuses_grab(&app, &ui, by_key),
            Press::SliderStep { by_key } => refuses_step(&app, &ui, Hold::of_slider(by_key)),
            Press::NumberKey { repeat: true } => refuses_step(&app, &ui, Hold::NumberKey),
            Press::NumberChange { typed: true } => {
                let now = outside_changes(&ui);
                let before = ui.borrow_mut().seen_changes.typing_began_with(place);
                let was_replaced = has_other_values(before, now)
                    || has_open_tool(&app) && before.drafts != now.drafts;
                was_replaced && refuse(&app)
            }
            Press::NumberText { .. } => {
                let now = outside_changes(&ui);
                let was_replaced = has_open_tool(&app) && {
                    let before = ui.borrow_mut().seen_changes.typing_began_with(place);
                    before.drafts != now.drafts
                };
                was_replaced && refuse(&app)
            }
            Press::FieldFocus => {
                ui.borrow_mut().seen_changes.typing_ends();
                return Verdict::Pass;
            }
            Press::Composition { goes_on } => {
                ui.borrow_mut().seen_changes.composes(place, goes_on);
                return Verdict::Pass;
            }
            Press::NumberChange { typed: false } | Press::NumberKey { repeat: false } => {
                let refused = shows_old_values(&ui) && refuse(&app) || refuses_action(&app, &ui);
                if !refused && matches!(press, Press::NumberKey { .. }) {
                    let now = outside_changes(&ui);
                    let seen = &mut ui.borrow_mut().seen_changes;
                    seen.grab(place, Hold::NumberKey, now, Vec::new());
                }
                refused
            }
            Press::MiddleDown => {
                let now = outside_changes(&ui);
                ui.borrow_mut().seen_changes.middle_press = Some(now);
                return Verdict::Pass;
            }
            Press::MiddleUp => {
                let before = ui.borrow_mut().seen_changes.middle_press.take();
                let now = outside_changes(&ui);
                let changed = before.is_some_and(|before| {
                    target_changed(&app, before, now) || has_other_values(before, now)
                });
                !viewport_owns_release(&app, &ui)
                    && (changed && refuse(&app) || refuses_action(&app, &ui))
            }
            Press::OtherFinger | Press::Typing | Press::CloseWindow => return Verdict::Pass,
            Press::ComposedForOtherText => refuse(&app),
            Press::Escape { repeat } => {
                has_open_tool(&app) && (repeat || refuses_action(&app, &ui))
            }
            Press::Assistive => {
                let now = outside_changes(&ui);
                ui.borrow_mut().seen_changes.completed_press = now;
                refuses_action(&app, &ui)
            }
            Press::Enter { repeat } => repeat || refuses_enter(&app, &ui),
            Press::Space { repeat } => {
                let types = app.get_shortcut_input_blocked() || ui.borrow().viewport.looking();
                !types && (repeat || refuses_space(&app, &ui))
            }
        };
        if refused {
            Verdict::Refuse
        } else {
            Verdict::Pass
        }
    });
}

fn judge_dialog(app: &AppWindow, ui: &SharedUi, id: WindowId, press: Press) -> Verdict {
    let place = Place::Dialog(id);
    let now = outside_changes(ui);
    let take_held = || std::mem::take(&mut ui.borrow_mut().seen_changes.held);
    let window = draft_windows::with_id(&ui.borrow(), id);
    let lists_objects = window.is_some();
    let refuse = || refuse_in(window.as_ref(), app, ui);
    let still_types_for_replaced_draft = || {
        let seen = &mut ui.borrow_mut().seen_changes;
        seen.still_types_for_replaced_draft(id)
    };
    let accept = || {
        if let Some(window) = &window {
            let shown = &mut ui.borrow_mut().seen_changes.dialog_refusal;
            shown.clear(window);
        }
        Verdict::Pass
    };
    let changed_since =
        |before| affects_windows(before, now) || lists_objects && before.map != now.map;
    let replaced_since = |before| changed_since(before) || has_other_values(before, now);
    let values_are_new = || {
        let seen = &ui.borrow().seen_changes;
        seen.windows_show_other_values(now)
            || is_within(seen.windows_followed_values, REACTION_TIME)
    };
    let mut changed_while_held = false;
    let pressed = match press {
        Press::OtherFinger => return Verdict::Pass,
        Press::ComposedForOtherText => {
            refuse();
            return Verdict::Refuse;
        }
        Press::FieldFocus => {
            ui.borrow_mut().seen_changes.typing_ends();
            return Verdict::Pass;
        }
        Press::Composition { goes_on } => {
            ui.borrow_mut().seen_changes.composes(place, goes_on);
            return Verdict::Pass;
        }
        Press::SliderGrab { by_key: true } if pointer_lock::pointer_held() => {
            return Verdict::Refuse;
        }
        Press::SliderGrab { by_key: false } => {
            let pressed = ui.borrow().seen_changes.pressed().unwrap_or(now);
            if (replaced_since(pressed) || values_are_new()) && refuse() {
                return Verdict::Refuse;
            }
            let seen = &mut ui.borrow_mut().seen_changes;
            seen.grab(place, Hold::Pointer, pressed, Vec::new());
            return Verdict::Pass;
        }
        Press::SliderStep { .. } | Press::NumberKey { repeat: true } => {
            let hold = match press {
                Press::SliderStep { by_key } => Hold::of_slider(by_key),
                _ => Hold::NumberKey,
            };
            let stale = {
                let grabs = &ui.borrow().seen_changes.grabs;
                let grab = grabs.get(&(place, hold));
                grab.is_some_and(|grab| replaced_since(grab.changes))
            };
            return if stale && refuse() {
                Verdict::Refuse
            } else {
                Verdict::Pass
            };
        }
        Press::MiddleDown => {
            ui.borrow_mut().seen_changes.middle_press = Some(now);
            return Verdict::Pass;
        }
        Press::MiddleUp => {
            let before = ui.borrow_mut().seen_changes.middle_press.take();
            changed_while_held = before.is_some_and(replaced_since);
            true
        }
        Press::Typing => {
            draft_windows::show_now(ui);
            return if still_types_for_replaced_draft() && refuse() {
                Verdict::Refuse
            } else {
                accept()
            };
        }
        Press::NumberChange { typed: true } => {
            let before = ui.borrow_mut().seen_changes.typing_began_with(place);
            let was_replaced =
                has_other_values(before, now) || lists_objects && before.drafts != now.drafts;
            return if was_replaced && refuse() {
                Verdict::Refuse
            } else {
                Verdict::Pass
            };
        }
        Press::NumberText { was_replaced } => {
            let before = ui.borrow_mut().seen_changes.typing_began_with(place);
            let belongs_to_other = (has_other_values(before, now)
                || lists_objects && before.drafts != now.drafts)
                && ui.borrow_mut().seen_changes.typing_lost_text(was_replaced);
            return if belongs_to_other && refuse() {
                Verdict::Refuse
            } else {
                Verdict::Pass
            };
        }
        Press::PointerLost => {
            take_held();
            return Verdict::CancelClick;
        }
        Press::PointerUp => {
            let pointer = (place, Hold::Pointer);
            ui.borrow_mut().seen_changes.grabs.remove(&pointer);
            let changed = match take_held() {
                Held::Free => false,
                Held::Refused => return Verdict::Refuse,
                Held::Accepted(before) => replaced_since(before) || now.clipboard_is_written,
            };
            return if changed && refuse() {
                Verdict::CancelClick
            } else {
                Verdict::Pass
            };
        }
        Press::Enter { repeat } | Press::Space { repeat } | Press::Escape { repeat } => {
            if still_types_for_replaced_draft() && refuse() {
                return Verdict::Refuse;
            }
            !repeat
        }
        Press::PointerDown
        | Press::SliderGrab { by_key: true }
        | Press::NumberChange { typed: false }
        | Press::NumberKey { repeat: false }
        | Press::CloseWindow
        | Press::Assistive => true,
    };
    let is_new = {
        let seen = &ui.borrow().seen_changes;
        affects_windows(seen.in_windows, now)
            || now.clipboard_is_written
            || is_within(seen.windows_followed, REACTION_TIME)
            || lists_objects
                && (seen.in_windows.map != now.map
                    || is_within(seen.windows_followed_map, REACTION_TIME))
    };
    let only_leaves = matches!(press, Press::Escape { .. } | Press::CloseWindow);
    let is_new = is_new || !only_leaves && values_are_new();
    let refused = !pressed || (changed_while_held || is_new) && refuse();
    remember_press(&mut ui.borrow_mut().seen_changes, id, press, refused, now);
    if refused { Verdict::Refuse } else { accept() }
}

fn remember_press(
    seen: &mut SeenChanges,
    id: WindowId,
    press: Press,
    refused: bool,
    now: OutsideChanges,
) {
    let place = Place::Dialog(id);
    if press == Press::PointerDown {
        seen.grabs.remove(&(place, Hold::Pointer));
        seen.held = if refused {
            Held::Refused
        } else {
            Held::Accepted(now)
        };
    }
    if refused {
        return;
    }
    let key = match press {
        Press::SliderGrab { .. } => Some(Hold::SliderKey),
        Press::NumberKey { .. } => Some(Hold::NumberKey),
        _ => None,
    };
    if let Some(key) = key {
        seen.grab(place, key, now, Vec::new());
    }
    if key.is_some() || matches!(press, Press::PointerDown | Press::NumberChange { .. }) {
        seen.replaced_drafts.remove(&id);
    }
}

/// The main window can belong to a map that is not in front.
fn refuse_in(window: Option<&draft_windows::ShownPanel>, app: &AppWindow, ui: &SharedUi) -> bool {
    let Some(window) = window else {
        return refuse(&pointer_lock::active_app().unwrap_or_else(|| app.clone_strong()));
    };
    let shown = &mut ui.borrow_mut().seen_changes.dialog_refusal;
    shown.show(window);
    true
}

fn refuses_enter(app: &AppWindow, ui: &SharedUi) -> bool {
    let refused = refuses_action(app, ui);
    let now = outside_changes(ui);
    let seen = &mut ui.borrow_mut().seen_changes;
    seen.refusal = refused.then(Instant::now);
    seen.completed_press = now;
    refused
}

fn refuses_space(app: &AppWindow, ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let refusal = {
        let seen = &mut ui.borrow_mut().seen_changes;
        seen.completed_press = now;
        seen.refusal
    };
    is_within(refusal, TYPING_AFTER_REFUSAL) || refuses_action(app, ui)
}

fn refuses_pointer(app: &AppWindow, ui: &SharedUi) -> bool {
    app.global::<SliderDrag>().set_active(false);
    app.global::<AssetShelf>().set_dragging(false);
    let in_viewport = app.get_pointer_over_viewport();
    let refused = (!in_viewport || has_open_tool(app)) && refuses_action(app, ui);
    let now = outside_changes(ui);
    let seen = &mut ui.borrow_mut().seen_changes;
    seen.refusal = refused.then(Instant::now);
    seen.pointer_press = now;
    seen.grabs.remove(&(Place::Main, Hold::Pointer));
    seen.held = if refused {
        Held::Refused
    } else if in_viewport {
        Held::Free
    } else {
        Held::Accepted(now)
    };
    refused
}

fn drags_a_value(app: &AppWindow) -> bool {
    pointer_lock::pointer_held()
        && (app.global::<SliderDrag>().get_active() || app.global::<AssetShelf>().get_dragging())
}

fn cancel_click(app: &AppWindow) -> Verdict {
    app.global::<MenuPress>().set_cancelled(true);
    Verdict::CancelClick
}

/// After one of two held buttons is released, the other one acts wherever the
/// pointer is. Then the view gives up what it was doing.
fn viewport_owns_release(app: &AppWindow, ui: &SharedUi) -> bool {
    let Some(capture) = ui.borrow().pane_capture else {
        return false;
    };
    let owns = !capture.is_loose() || app.get_pointer_over_viewport();
    if !owns {
        app.invoke_viewport_focus_lost();
    }
    owns
}

fn drop_press(app: &AppWindow, ui: &SharedUi) -> Verdict {
    ui.borrow_mut().seen_changes.held = Held::Free;
    app.global::<AssetShelf>().set_dragging(false);
    if app.get_viewport_capture_pane() >= 0 {
        app.invoke_viewport_focus_lost();
        Verdict::Pass
    } else {
        cancel_click(app)
    }
}

fn target_changed(app: &AppWindow, before: OutsideChanges, now: OutsideChanges) -> bool {
    target_changed_for(app, before, now, drags_a_value(app))
}

/// A drag only needs its own value, so other edits of the map do not matter.
fn target_changed_for(
    app: &AppWindow,
    before: OutsideChanges,
    now: OutsideChanges,
    drags: bool,
) -> bool {
    let tool_changed =
        before.shown != now.shown || before.drafts != now.drafts || before.map != now.map && !drags;
    before.selection != now.selection
        || clipboard_changed(before, now)
        || has_open_tool(app) && tool_changed
}

fn shows_old_values(ui: &SharedUi) -> bool {
    let now = outside_changes(ui);
    let seen = &ui.borrow().seen_changes;
    has_other_values(seen.counted, now) || is_within(seen.shown, REACTION_TIME)
}

fn refuses_grab(app: &AppWindow, ui: &SharedUi, by_key: bool) -> bool {
    if by_key && pointer_lock::pointer_held() {
        return true;
    }
    let rows = app.get_entity_properties();
    let values = rows.iter().map(|row| (row.key, row.value));
    let values = values.collect::<Vec<_>>();
    let now = outside_changes(ui);
    if (shows_old_values(ui) || !are_stored(ui, &values)) && refuse(app)
        || by_key && refuses_action(app, ui)
    {
        return true;
    }
    {
        let seen = &mut ui.borrow_mut().seen_changes;
        let pressed = seen.pressed().filter(|_| !by_key);
        let hold = Hold::of_slider(by_key);
        seen.grab(Place::Main, hold, pressed.unwrap_or(now), values);
    }
    refuses_step(app, ui, Hold::of_slider(by_key))
}

fn refuses_step(app: &AppWindow, ui: &SharedUi, hold: Hold) -> bool {
    let now = outside_changes(ui);
    let is_stale = {
        let ui_ref = ui.borrow();
        let grab = ui_ref.seen_changes.grabs.get(&(Place::Main, hold));
        grab.is_some_and(|grab| slider_target_changed(app, ui, grab, now))
    };
    is_stale && refuse(app)
}

fn slider_target_changed(app: &AppWindow, ui: &SharedUi, grab: &Grab, now: OutsideChanges) -> bool {
    target_changed(app, grab.changes, now) || slider_value_changed(ui, grab, now)
}

fn slider_value_changed(ui: &SharedUi, grab: &Grab, now: OutsideChanges) -> bool {
    has_other_values(grab.changes, now)
        || grab.changes.map != now.map && !are_stored(ui, &grab.values)
}

fn are_stored(ui: &SharedUi, values: &[(SharedString, SharedString)]) -> bool {
    let stored = entities::inspected_values(&lock(&ui.borrow().session));
    stored.is_none_or(|stored| stored == values)
}

/// A dragged tile that is gone cannot end the drag itself.
fn end_drag_after_release(app: &AppWindow) {
    let app = app.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Some(app) = app.upgrade() {
            app.global::<AssetShelf>().set_dragging(false);
        }
    });
}

fn judge_release(app: &AppWindow, ui: &SharedUi) -> Verdict {
    let now = outside_changes(ui);
    let (held, grab) = {
        let seen = &mut ui.borrow_mut().seen_changes;
        seen.completed_press = seen.pointer_press;
        let grab = seen.grabs.remove(&(Place::Main, Hold::Pointer));
        (std::mem::take(&mut seen.held), grab)
    };
    if viewport_owns_release(app, ui) {
        return Verdict::Pass;
    }
    let before = match held {
        Held::Free => return Verdict::Pass,
        Held::Refused => {
            refuse(app);
            return Verdict::Refuse;
        }
        Held::Accepted(before) => before,
    };
    if app.global::<AssetShelf>().get_dragging() {
        // The view checks what an asset is dropped on.
        end_drag_after_release(app);
        return Verdict::Pass;
    }
    let drags = app.global::<SliderDrag>().get_active();
    let slider_changed = drags
        && grab.is_some_and(|grab| {
            target_changed_for(app, grab.changes, now, drags)
                || slider_value_changed(ui, &grab, now)
        });
    let target_changed = target_changed_for(app, before, now, drags);
    if (target_changed || has_other_values(before, now) || slider_changed) && refuse(app) {
        cancel_click(app)
    } else {
        Verdict::Pass
    }
}
