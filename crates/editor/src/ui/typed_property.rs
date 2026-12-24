use i_slint_core::{item_tree::ItemWeak, window::WindowInner};

use super::*;
use session::extent::Extent;

const RENAME_WAITS: &str = "Check the new name in the rename window first.";
const NAME_WAITS: &str = "Press Enter in the Name field to check the new name.";

/// A name can need a decision in the rename window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    InWindow,
    Never,
}

pub(super) struct TypedProperty {
    generation: u64,
    seen: (u64, u64),
    objects: Vec<ObjectId>,
    field: Field,
    stored: Stored,
    text: String,
    entered: bool,
    focus: ItemWeak,
    window_focused: bool,
}

/// The class and the type tell what a text means, such as a number or a name.
#[derive(Default, PartialEq, Eq)]
struct Stored {
    text: Option<String>,
    kind: Option<String>,
    class: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Field {
    Value(String),
    Component(String, usize),
    New(String),
    Extent(Extent, usize),
}

impl Field {
    fn key(&self) -> &str {
        match self {
            Self::Value(key) | Self::Component(key, _) | Self::New(key) => key,
            Self::Extent(..) => "",
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Extent(Extent::Size, _) => "The size".into(),
            Self::Extent(Extent::Corner, _) => "The position".into(),
            _ => self.key().into(),
        }
    }

    fn target(&self, session: &Session) -> Vec<ObjectId> {
        match self {
            Self::Extent(..) => session.selected_ids(),
            _ => single_selected_entity(session)
                .map(ObjectId::Entity)
                .into_iter()
                .collect(),
        }
    }

    fn stored(&self, session: &Session, objects: &[ObjectId]) -> Stored {
        if let Self::Extent(extent, axis) = self {
            let extents = session.brush_extent(objects, *extent);
            return Stored {
                text: extents.map(|extents| extents[*axis].to_string()),
                ..Stored::default()
            };
        }
        let Some(entity) = only_entity(objects) else {
            return Stored::default();
        };
        let class = session
            .document()
            .entity(entity)
            .and_then(|entity| entity.classname())
            .map(str::to_owned);
        let field = session.entity_inspector(entity).ok().and_then(|inspector| {
            let mut fields = inspector.properties.into_iter();
            fields.find(|field| field.key.eq_ignore_ascii_case(self.key()))
        });
        let Some(field) = field else {
            return Stored {
                class,
                ..Stored::default()
            };
        };
        let text = match self {
            Self::Component(_, index) => {
                let mut parts = field.value.split_whitespace();
                parts.nth(*index).map(str::to_owned)
            }
            _ => Some(field.value),
        };
        Stored {
            text,
            kind: Some(field.kind),
            class,
        }
    }
}

fn seen_state(session: &Session) -> (u64, u64) {
    (session.document().revision(), session.definitions_serial())
}

impl TypedProperty {
    fn changed_elsewhere(&mut self, session: &Session) -> bool {
        let seen = seen_state(session);
        if self.seen == seen {
            return false;
        }
        self.seen = seen;
        self.field.stored(session, &self.objects) != self.stored
    }

    fn still_exists(&self, session: &Session) -> bool {
        let mut objects = self.objects.iter();
        session.document_generation() == self.generation
            && objects.all(|id| session.selection_contains(*id))
    }

    fn matches(&self, stored: &str) -> bool {
        let Field::Extent(..) = self.field else {
            return stored == self.text;
        };
        let (Ok(stored), Ok(typed)) = (stored.parse::<f64>(), self.text.trim().parse::<f64>())
        else {
            return false;
        };
        stored == typed || !self.entered && crate::components_ui::number(stored) == self.text
    }
}

enum Outcome {
    Settled,
    Refused,
    NeedsRename(u32),
    WaitsForRename,
}

fn only_entity(objects: &[ObjectId]) -> Option<u32> {
    match objects {
        [ObjectId::Entity(id)] => Some(*id),
        _ => None,
    }
}

fn extent_field(corner: bool, axis: i32) -> Field {
    let extent = if corner { Extent::Corner } else { Extent::Size };
    Field::Extent(extent, axis as usize)
}

pub(super) fn bind(app: &AppWindow, ui: &SharedUi) {
    root_callback!(@typing app, ui, on_property_typed, |app; key, value| {
        remember(&app.unwrap(), &ui, Field::Value(key.into()), value.into());
    });
    root_callback!(@typing app, ui, on_property_component_typed, |app; key, index, value| {
        let field = Field::Component(key.into(), index as usize);
        remember(&app.unwrap(), &ui, field, value.into());
    });
    root_callback!(@typing app, ui, on_new_property_typed, |app| {
        let app = app.unwrap();
        let key = app.get_new_property_key();
        let value = app.get_new_property_value();
        if key.trim().is_empty() || value.is_empty() {
            let belongs_to_form = ui
                .borrow()
                .typed_property
                .as_ref()
                .is_some_and(|typed| matches!(typed.field, Field::New(_)));
            if belongs_to_form {
                ui.borrow_mut().typed_property = None;
                lock(&session_of(&ui)).set_typed_value(None);
            } else {
                apply(&app, &ui);
            }
        } else {
            remember(&app, &ui, Field::New(key.trim().into()), value.into());
        }
    });
    root_callback!(@typing app, ui, on_property_edited, |app; key, value| {
        commit(&app.unwrap(), &ui, Field::Value(key.into()), value.into());
    });
    root_callback!(@typing app, ui, on_property_component_edited, |app; key, index, value| {
        let field = Field::Component(key.into(), index as usize);
        commit(&app.unwrap(), &ui, field, value.into());
    });
    root_callback!(@typing app, ui, on_new_property_entered, |app| {
        let app = app.unwrap();
        let key = app.get_new_property_key();
        if !key.trim().is_empty() {
            let value = app.get_new_property_value();
            commit(&app, &ui, Field::New(key.trim().into()), value.into());
        }
    });
    root_callback!(@typing app, ui, on_extent_typed, |app; corner, axis, value| {
        remember(&app.unwrap(), &ui, extent_field(corner, axis), value.into());
    });
    root_callback!(@typing app, ui, on_extent_edited, |app; corner, axis, value| {
        commit(&app.unwrap(), &ui, extent_field(corner, axis), value.into());
    });
    root_callback!(@typing app, ui, on_property_typing_cancelled, |app| {
        let app = app.unwrap();
        if ui.borrow_mut().typed_property.take().is_some() {
            clear_new_property(&app);
            let shared = session_of(&ui);
            let mut session = lock(&shared);
            session.set_typed_value(None);
            show_stored(&app, &mut session);
        }
    });
}

fn remember(app: &AppWindow, ui: &SharedUi, field: Field, text: String) {
    let other_field = ui.borrow().typed_property.as_ref().is_some_and(|typed| {
        let same_form = matches!((&typed.field, &field), (Field::New(_), Field::New(_)));
        typed.field != field && !same_form
    });
    if other_field && !apply(app, ui) {
        return;
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    if app.get_inspector_target() != inspector_stamp(&session).as_str() {
        refuse(app, &mut session, changed_while_typing(&field));
        return;
    }
    let objects = field.target(&session);
    if objects.is_empty() {
        return;
    }
    if let Some(typed) = &mut ui.borrow_mut().typed_property
        && typed.field == field
        && typed.objects == objects
        && typed.generation == session.document_generation()
    {
        typed.text = text;
        session.set_typed_value(Some(typed.text.clone()));
        return;
    }
    if !shows_stored(app, &session, &field, &objects) {
        refuse(app, &mut session, changed_while_typing(&field));
        return;
    }
    let typed = TypedProperty {
        generation: session.document_generation(),
        seen: seen_state(&session),
        stored: field.stored(&session, &objects),
        objects,
        field,
        text,
        entered: false,
        focus: WindowInner::from_pub(app.window())
            .focus_item
            .borrow()
            .clone(),
        window_focused: pointer_lock::window_focused(app.window()),
    };
    session.set_typed_value(Some(typed.text.clone()));
    ui.borrow_mut().typed_property = Some(typed);
}

fn changed_while_typing(field: &Field) -> String {
    format!(
        "{} changed while you were typing. Check it and enter your value again.",
        field.label()
    )
}

fn shows_stored(app: &AppWindow, session: &Session, field: &Field, objects: &[ObjectId]) -> bool {
    match field {
        Field::New(_) => true,
        Field::Extent(extent, axis) => {
            let shown = match extent {
                Extent::Size => app.get_brush_size(),
                Extent::Corner => app.get_brush_corner(),
            };
            let stored = session
                .brush_extent(objects, *extent)
                .map(|values| values.to_array().map(crate::components_ui::number));
            axis_text(axis_texts(stored), *axis) == axis_text(shown, *axis)
        }
        Field::Value(_) | Field::Component(..) => {
            let (_, _, stored) = entities::selection_summary(session);
            shown(app, field) == text_in(stored.unwrap_or_default().into_iter(), field)
        }
    }
}

fn axis_text(texts: AxisTexts, axis: usize) -> SharedString {
    match axis {
        0 => texts.x,
        1 => texts.y,
        _ => texts.z,
    }
}

fn shown(app: &AppWindow, field: &Field) -> Option<SharedString> {
    text_in(app.get_entity_properties().iter(), field)
}

fn text_in(mut rows: impl Iterator<Item = KeyValue>, field: &Field) -> Option<SharedString> {
    let row = rows.find(|row| row.key == field.key())?;
    match field {
        Field::Value(_) => Some(row.value),
        Field::Component(_, index) if row.control == "vector" => row.components.row_data(*index),
        Field::Component(..) => Some(row.intensity),
        Field::New(_) | Field::Extent(..) => None,
    }
}

fn commit(app: &AppWindow, ui: &SharedUi, field: Field, text: String) {
    let captured = {
        let mut ui = ui.borrow_mut();
        let typed = ui
            .typed_property
            .as_mut()
            .filter(|typed| typed.field == field);
        if let Some(typed) = typed {
            typed.text.clone_from(&text);
            typed.entered = true;
            true
        } else {
            false
        }
    };
    let untouched = shown(app, &field).is_some_and(|shown| shown == text);
    if !apply(app, ui) || captured || untouched || matches!(field, Field::Extent(..)) {
        return;
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let Some(entity) = inspected_entity(app, &mut session) else {
        return;
    };
    let outcome = write(app, &mut session, &[ObjectId::Entity(entity)], &field, text);
    drop(session);
    finish(app, ui, outcome);
}

fn refused_by_this_click(ui: &SharedUi) -> bool {
    ui.try_borrow_mut()
        .is_ok_and(|mut ui| std::mem::take(&mut ui.typed_property_refused))
}

pub(super) fn settle(app: &AppWindow, ui: &SharedUi) -> bool {
    let refused = refused_by_this_click(ui);
    apply(app, ui) && !refused
}

/// For agents, which may not bring a window to the front. A name that needs a
/// decision there stays in its field.
pub(super) fn settle_silently(app: &AppWindow, ui: &SharedUi) -> bool {
    let refused = refused_by_this_click(ui);
    matches!(write_typed(app, ui, Asks::Never), Outcome::Settled) && !refused
}

fn name_needs_window(session: &mut Session, typed: &TypedProperty) -> bool {
    if !typed.field.key().eq_ignore_ascii_case("targetname") {
        return false;
    }
    let is_current =
        typed.still_exists(session) && typed.field.stored(session, &typed.objects) == typed.stored;
    let Some(entity) = only_entity(&typed.objects).filter(|_| is_current) else {
        return false;
    };
    session.rename_waits_for_user() || session.rename_needs_decision(entity, typed.text.trim())
}

pub(super) fn apply(app: &AppWindow, ui: &SharedUi) -> bool {
    let outcome = write_typed(app, ui, Asks::InWindow);
    finish(app, ui, outcome)
}

fn write_typed(app: &AppWindow, ui: &SharedUi, asks: Asks) -> Outcome {
    let Ok(mut owner) = ui.try_borrow_mut() else {
        return Outcome::Settled;
    };
    let Some(typed) = owner.typed_property.take() else {
        return Outcome::Settled;
    };
    drop(owner);
    let shared = session_of(ui);
    let mut session = lock(&shared);
    if asks == Asks::Never && name_needs_window(&mut session, &typed) {
        ui.borrow_mut().typed_property = Some(typed);
        app.set_message(NAME_WAITS.into());
        return Outcome::Refused;
    }
    session.set_typed_value(None);
    write_unless_changed(app, &mut session, typed)
}

fn write_unless_changed(app: &AppWindow, session: &mut Session, typed: TypedProperty) -> Outcome {
    let exists = typed.still_exists(session);
    let stored = if exists {
        typed.field.stored(session, &typed.objects)
    } else {
        Stored::default()
    };
    if !exists
        || stored
            .text
            .as_ref()
            .is_some_and(|stored| typed.matches(stored))
    {
        if matches!(typed.field, Field::New(_)) {
            clear_new_property(app);
        }
        return Outcome::Settled;
    }
    if stored != typed.stored {
        if matches!(typed.field, Field::New(_)) {
            clear_new_property(app);
        }
        refuse(app, session, changed_while_typing(&typed.field));
        return Outcome::Refused;
    }
    write(app, session, &typed.objects, &typed.field, typed.text)
}

fn finish(app: &AppWindow, ui: &SharedUi, outcome: Outcome) -> bool {
    match outcome {
        Outcome::Settled => true,
        Outcome::Refused => false,
        Outcome::NeedsRename(entity) => {
            show_entity_rename_window(app, ui, entity);
            app.set_message(RENAME_WAITS.into());
            false
        }
        Outcome::WaitsForRename => rename_decided(app, ui),
    }
}

pub(super) fn unsettled(titles: &str) -> String {
    format!("Check the values you typed in {titles}, then try again.")
}

pub(super) fn settle_names(app: &AppWindow, ui: &SharedUi) -> bool {
    settle(app, ui) && rename_decided(app, ui)
}

pub(super) fn rename_decided(app: &AppWindow, ui: &SharedUi) -> bool {
    let waiting = {
        let shared = session_of(ui);
        let session = lock(&shared);
        session
            .rename_draft()
            .filter(|draft| draft.waits_for_user)
            .map(|draft| draft.entity)
    };
    let Some(entity) = waiting else {
        return true;
    };
    show_entity_rename_window(app, ui, entity);
    app.set_message("Apply or cancel the rename in its window first.".into());
    false
}

pub(super) fn apply_when_left(app: &AppWindow, ui: &SharedUi) {
    let clicking = pointer_lock::pointer_held();
    if !clicking {
        ui.borrow_mut().typed_property_refused = false;
    }
    let left = {
        let mut owner = ui.borrow_mut();
        let owner = &mut *owner;
        let Some(typed) = &mut owner.typed_property else {
            return;
        };
        if owner.pane_capture.is_some() {
            return;
        }
        let session = lock(&owner.session);
        let log_shown = owner.seen_log == session.log_serial();
        field_left(app, typed)
            || typed.field.target(&session) != typed.objects
            || log_shown && typed.changed_elsewhere(&session)
    };
    if left && !apply(app, ui) {
        ui.borrow_mut().typed_property_refused = clicking;
    }
}

fn field_left(app: &AppWindow, typed: &TypedProperty) -> bool {
    let window = WindowInner::from_pub(app.window());
    if !window.active_popups().is_empty() {
        return false;
    }
    let focus = window.focus_item.borrow();
    let gone = focus.upgrade().is_none_or(|item| !item.is_visible());
    let in_new_property = matches!(typed.field, Field::New(_)) && app.get_new_property_focused();
    let window_left = typed.window_focused && !pointer_lock::window_focused(app.window());
    gone || window_left || (*focus != typed.focus && !in_new_property)
}

fn write(
    app: &AppWindow,
    session: &mut Session,
    objects: &[ObjectId],
    field: &Field,
    text: String,
) -> Outcome {
    if let Field::Extent(extent, axis) = field {
        return resize(app, session, objects, (*extent, *axis), &text);
    }
    let Some(entity) = only_entity(objects) else {
        return Outcome::Settled;
    };
    if matches!(field, Field::New(_)) {
        clear_new_property(app);
    }
    if field.key().eq_ignore_ascii_case("targetname") {
        return rename(app, session, entity, text);
    }
    let result = match field {
        Field::Component(key, index) => {
            session.set_entity_component(Actor::User, entity, key, *index, &text)
        }
        Field::Value(key) | Field::New(key) => {
            session.set_entity_properties(Actor::User, entity, &[(key.clone(), Some(text))])
        }
        Field::Extent(..) => Ok(()),
    };
    accepted(app, session, result)
}

fn resize(
    app: &AppWindow,
    session: &mut Session,
    objects: &[ObjectId],
    (extent, axis): (Extent, usize),
    text: &str,
) -> Outcome {
    let result = text
        .trim()
        .parse()
        .map_err(|_| format!("{text} is not a number"))
        .and_then(|value| {
            session.set_brush_extent(
                Actor::User,
                objects,
                extent,
                axis,
                value,
                app.get_transform_texture_lock(),
            )
        });
    accepted(app, session, result)
}

pub(super) fn clear_name(app: &AppWindow, ui: &SharedUi) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let Some(entity) = inspected_entity(app, &mut session) else {
        return;
    };
    let named = session
        .document()
        .entity(entity)
        .and_then(|entity| entity.properties.get("targetname"))
        .is_some_and(|name| !name.is_empty());
    let outcome = if named {
        rename(app, &mut session, entity, String::new())
    } else {
        let removal = [("targetname".to_owned(), None)];
        let result = session.set_entity_properties(Actor::User, entity, &removal);
        accepted(app, &mut session, result)
    };
    drop(session);
    finish(app, ui, outcome);
}

fn rename(app: &AppWindow, session: &mut Session, entity: u32, name: String) -> Outcome {
    if session.rename_waits_for_user() {
        show_stored(app, session);
        return Outcome::WaitsForRename;
    }
    match session.rename_entity_directly(Actor::User, entity, name.trim()) {
        Ok(true) => Outcome::Settled,
        Ok(false) => {
            show_stored(app, session);
            Outcome::NeedsRename(entity)
        }
        Err(message) => {
            refuse(app, session, message);
            Outcome::Refused
        }
    }
}

fn accepted(app: &AppWindow, session: &mut Session, result: Result<(), String>) -> Outcome {
    let Err(message) = result else {
        return Outcome::Settled;
    };
    refuse(app, session, message);
    Outcome::Refused
}

fn refuse(app: &AppWindow, session: &mut Session, message: String) {
    show_stored(app, session);
    app.set_message(message.into());
}

fn show_stored(app: &AppWindow, session: &mut Session) {
    app.set_entity_properties(ModelRc::default());
    app.set_brush_extent_resets(app.get_brush_extent_resets() + 1);
    refresh_panel(app, session);
}

fn clear_new_property(app: &AppWindow) {
    app.set_new_property_key("".into());
    app.set_new_property_value("".into());
}
