use i_slint_core::{item_tree::ItemWeak, window::WindowInner};

use super::*;

pub(super) struct TypedProperty {
    generation: u64,
    entity: u32,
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
}

impl Field {
    fn key(&self) -> &str {
        match self {
            Self::Value(key) | Self::Component(key, _) | Self::New(key) => key,
        }
    }

    fn shown(&self, session: &Session, entity: u32) -> Option<String> {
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
            Self::Value(_) | Self::New(_) => Some(field.value.clone()),
        }
    }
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
    let Some(entity) = single_selected_entity(&session) else {
        return;
    };
    let typed = TypedProperty {
        generation: session.document_generation(),
        entity,
        shown: field.shown(&session, entity),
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
    let entity = inspected_entity(app, &mut lock(&session_of(ui)));
    if let Some(entity) = entity {
        write(app, ui, entity, &field, text);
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
            && session.document().entity(typed.entity).is_some()
            && typed.field.shown(&session, typed.entity) == typed.shown
            && typed.shown.as_deref() != Some(typed.text.as_str())
    };
    if changed {
        write(app, ui, typed.entity, &typed.field, typed.text);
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
        field_left(app, typed) || single_selected_entity(&lock(&ui.session)) != Some(typed.entity)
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

fn write(app: &AppWindow, ui: &SharedUi, entity: u32, field: &Field, text: String) {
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
    };
    if let Err(message) = result {
        show_stored(app, &mut session);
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
