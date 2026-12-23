use i_slint_core::{item_tree::ItemWeak, window::WindowInner};

use super::*;
use session::extent::Extent;

pub(super) struct TypedProperty {
    generation: u64,
    objects: Vec<ObjectId>,
    field: Field,
    shown: Option<String>,
    text: String,
    focus: ItemWeak,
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

    fn target(&self, session: &Session) -> Vec<ObjectId> {
        match self {
            Self::Extent(..) => session.selected_ids(),
            _ => single_selected_entity(session)
                .map(ObjectId::Entity)
                .into_iter()
                .collect(),
        }
    }

    fn shown(&self, session: &Session, objects: &[ObjectId]) -> Option<String> {
        if let Self::Extent(extent, axis) = self {
            let value = session.brush_extent(objects, *extent)?[*axis];
            return Some(crate::components_ui::number(value));
        }
        let entity = only_entity(objects)?;
        let inspector = session.entity_inspector(entity).ok()?;
        let field = inspector
            .properties
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(self.key()))?;
        match self {
            Self::Component(_, index) => field
                .value
                .split_whitespace()
                .nth(*index)
                .map(str::to_owned),
            _ => Some(field.value.clone()),
        }
    }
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
            ui.borrow_mut().typed_property = None;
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
            show_stored(&app, &mut lock(&session_of(&ui)));
        }
    });
}

fn remember(app: &AppWindow, ui: &SharedUi, field: Field, text: String) {
    let other_field = ui
        .borrow()
        .typed_property
        .as_ref()
        .is_some_and(|typed| typed.field != field && !matches!(typed.field, Field::New(_)));
    if other_field {
        apply(app, ui);
    }
    let shared = session_of(ui);
    let session = lock(&shared);
    if app.get_inspector_target() != session.selection_stamp().as_str() {
        return;
    }
    let objects = field.target(&session);
    if objects.is_empty() {
        return;
    }
    let typed = TypedProperty {
        generation: session.document_generation(),
        shown: field.shown(&session, &objects),
        objects,
        field,
        text,
        focus: WindowInner::from_pub(app.window())
            .focus_item
            .borrow()
            .clone(),
    };
    ui.borrow_mut().typed_property = Some(typed);
}

fn commit(app: &AppWindow, ui: &SharedUi, field: Field, text: String) {
    {
        let mut ui = ui.borrow_mut();
        if ui
            .typed_property
            .as_ref()
            .is_some_and(|typed| typed.field == field)
        {
            ui.typed_property = None;
        }
    }
    apply(app, ui);
    let objects = {
        let shared = session_of(ui);
        let mut session = lock(&shared);
        match field {
            Field::Extent(..) => field.target(&session),
            _ => inspected_entity(app, &mut session)
                .map(ObjectId::Entity)
                .into_iter()
                .collect(),
        }
    };
    if !objects.is_empty() {
        write(app, ui, &objects, &field, text);
    }
}

pub(super) fn apply(app: &AppWindow, ui: &SharedUi) {
    let Ok(mut owner) = ui.try_borrow_mut() else {
        return;
    };
    let Some(typed) = owner.typed_property.take() else {
        return;
    };
    drop(owner);
    let changed = {
        let shared = session_of(ui);
        let session = lock(&shared);
        session.document_generation() == typed.generation
            && typed
                .objects
                .iter()
                .all(|id| session.document().contains(*id))
            && typed.field.shown(&session, &typed.objects) == typed.shown
            && typed.shown.as_deref() != Some(typed.text.as_str())
    };
    if changed {
        write(app, ui, &typed.objects, &typed.field, typed.text);
    } else if matches!(typed.field, Field::New(_)) {
        clear_new_property(app);
    }
}

pub(super) fn apply_when_left(app: &AppWindow, ui: &SharedUi) {
    let left = {
        let ui = ui.borrow();
        let Some(typed) = &ui.typed_property else {
            return;
        };
        if ui.pane_capture.is_some() {
            return;
        }
        field_left(app, typed) || typed.field.target(&lock(&ui.session)) != typed.objects
    };
    if left {
        apply(app, ui);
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
    gone || (*focus != typed.focus && !in_new_property)
}

fn write(app: &AppWindow, ui: &SharedUi, objects: &[ObjectId], field: &Field, text: String) {
    if let Field::Extent(extent, axis) = field {
        resize(app, ui, objects, (*extent, *axis), &text);
        return;
    }
    let Some(entity) = only_entity(objects) else {
        return;
    };
    if matches!(field, Field::New(_)) {
        clear_new_property(app);
    }
    if field.key().eq_ignore_ascii_case("targetname") {
        rename(app, ui, entity, text);
        return;
    }
    let shared = session_of(ui);
    let mut session = lock(&shared);
    let result = match field {
        Field::Component(key, index) => {
            session.set_entity_component(Actor::User, entity, key, *index, &text)
        }
        Field::Value(key) | Field::New(key) => {
            session.set_entity_properties(Actor::User, entity, &[(key.clone(), Some(text))])
        }
        Field::Extent(..) => Ok(()),
    };
    if let Err(message) = result {
        show_stored(app, &mut session);
        app.set_message(message.into());
    }
}

fn resize(
    app: &AppWindow,
    ui: &SharedUi,
    objects: &[ObjectId],
    (extent, axis): (Extent, usize),
    text: &str,
) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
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
    if let Err(message) = result {
        app.set_brush_extent_resets(app.get_brush_extent_resets() + 1);
        app.set_message(message.into());
    }
}

fn rename(app: &AppWindow, ui: &SharedUi, entity: u32, name: String) {
    let shared = session_of(ui);
    let mut session = lock(&shared);
    match session.rename_entity_directly(Actor::User, entity, name.trim()) {
        Ok(true) => {}
        Ok(false) => {
            show_stored(app, &mut session);
            drop(session);
            show_entity_rename_window(app, ui, entity, Some(name));
        }
        Err(message) => {
            show_stored(app, &mut session);
            app.set_message(message.into());
        }
    }
}

fn show_stored(app: &AppWindow, session: &mut Session) {
    app.set_entity_properties(ModelRc::default());
    refresh_panel(app, session);
}

fn clear_new_property(app: &AppWindow) {
    app.set_new_property_key("".into());
    app.set_new_property_value("".into());
}
