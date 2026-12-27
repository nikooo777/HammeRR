use crate::present::Present;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use slint::{ComponentHandle, Model as _, ModelRc, SharedString, VecModel};

use crate::identity::parse_id;
use crate::kept_rows::keep_rows;
use crate::list_picks::{Gesture, ListPicks, parse_ids};
use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{
    Actor, ManagedProperty, ObjectFilter, PropertyChange, PropertyTarget, SelectMode, Session,
};
use crate::{
    ColorWindow, DetailDictionaryWindow, ManagedFieldRow, MaterialWindow, ObjectReportRow,
    PropertiesWindow, ReportWindow, TypedValue,
};

fn token(window: &PropertiesWindow) -> Result<u64, String> {
    window
        .get_draft_token()
        .parse()
        .map_err(|_| "Reopen properties".into())
}

fn draft_stamp(session: &Session) -> slint::SharedString {
    format!(
        "{}:{}:{}",
        session.management_serial(),
        session.scene_serial(),
        session.definitions_serial()
    )
    .into()
}

fn show_pending(window: &PropertiesWindow, pending: usize) {
    window.set_summary(
        if pending == 0 {
            String::new()
        } else {
            crate::count::count(pending, "staged change", "staged changes")
        }
        .into(),
    );
    window.set_can_apply(pending > 0);
}

pub fn follow_properties(window: &PropertiesWindow, session: &Session) {
    if window.get_shown_stamp() != draft_stamp(session) {
        refresh_properties(window, session);
    }
}

const WHOLE_VALUE: i32 = -1;

fn typed_values(window: &PropertiesWindow) -> Vec<TypedValue> {
    window.get_typed_values().iter().collect()
}

fn set_typed_values(window: &PropertiesWindow, values: Vec<TypedValue>) {
    window.set_typed_values(ModelRc::new(VecModel::from(values)));
}

fn row_text(row: &ManagedFieldRow, component: i32) -> Option<SharedString> {
    match usize::try_from(component) {
        Ok(_) if row.field.control == "color" => Some(row.field.intensity.clone()),
        Ok(index) => row.field.components.row_data(index),
        Err(_) => Some(row.field.value.clone()),
    }
}

fn set_row_text(row: &mut ManagedFieldRow, component: i32, text: &SharedString) {
    let number = text.trim().parse::<f32>().ok();
    match usize::try_from(component) {
        Ok(_) if row.field.control == "color" => {
            row.field.intensity = text.clone();
            row.field.intensity_value = number.unwrap_or(row.field.intensity_value);
        }
        Ok(index) => row.field.components.set_row_data(index, text.clone()),
        Err(_) => {
            row.field.value = text.clone();
            row.field.number_value = number.unwrap_or(row.field.number_value);
        }
    }
}

/// Rows out of sight are built again from the model, so it has the typed text.
/// A value that changed elsewhere since then replaces that text.
fn keep_typed_values(window: &PropertiesWindow, rows: &mut [ManagedFieldRow]) -> bool {
    let mut lost_unfinished = false;
    let mut values = typed_values(window);
    values.retain(|value| {
        let row = rows.iter_mut().find(|row| row.field.key == value.key);
        let kept = row.is_some_and(|row| {
            let is_same = row_text(row, value.component).as_ref() == Some(&value.draft_text);
            if is_same {
                set_row_text(row, value.component, &value.text);
            }
            is_same
        });
        lost_unfinished |= !kept && value.unfinished;
        kept
    });
    set_typed_values(window, values);
    lost_unfinished
}

fn forget_typed_values(window: &PropertiesWindow, change: &PropertyChange) {
    let component = match change {
        PropertyChange::Component { index, .. } => i32::try_from(*index).ok(),
        _ => None,
    };
    let mut values = typed_values(window);
    values.retain(|value| {
        value.key != change.key()
            || component.is_some_and(|component| {
                value.component != component && value.component != WHOLE_VALUE
            })
    });
    set_typed_values(window, values);
}

/// Rows stay where they are while the window is open; new ones follow the row
/// that they belong after.
fn keep_row_order(
    window: &PropertiesWindow,
    properties: &mut [ManagedProperty],
    group: impl Fn(&ManagedProperty) -> u8,
) {
    let shown = window
        .get_fields()
        .iter()
        .enumerate()
        .map(|(place, row)| (row.field.key.to_string(), place))
        .collect::<HashMap<_, _>>();
    let mut last = None;
    let mut places = HashMap::new();
    for (order, property) in properties.iter().enumerate() {
        let key = &property.field.key;
        let place = shown.get(key.as_str()).copied();
        last = place.or(last);
        places.insert(key.clone(), (last, place.is_none(), order));
    }
    properties.sort_by_key(|property| (group(property), places[&property.field.key]));
}

fn pool_status(property: &ManagedProperty) -> SharedString {
    let local = &property.values[0];
    if property.field.read_only {
        return if local.stored.is_some() {
            format!(
                "Removal only · {}",
                local
                    .issue
                    .as_deref()
                    .expect("A read-only pool has a reason")
            )
            .into()
        } else {
            "No override".into()
        };
    }
    if let Some(issue) = &local.issue {
        return issue.as_str().into();
    }
    let inherited = property
        .inherited
        .as_ref()
        .expect("Pool settings inherit from the world");
    if let Some(issue) = &inherited.issue {
        return format!("Pool override · {issue}").into();
    }
    match (local.stored.is_some(), inherited.stored.is_some()) {
        (false, true) => "Inherited from World settings".into(),
        (false, false) => "Using the engine default".into(),
        (true, true) => format!(
            "Pool override · Remove to use {} from World settings",
            inherited.effective
        )
        .into(),
        (true, false) => format!(
            "Pool override · Remove to use the engine default ({})",
            inherited.effective
        )
        .into(),
    }
}

pub fn refresh_properties(window: &PropertiesWindow, session: &Session) {
    window.set_shown_stamp(draft_stamp(session));
    window.set_can_apply(false);
    window.set_world_settings(false);
    let Some(draft) = session.property_draft() else {
        window.set_pool_settings(false);
        window.set_fields(ModelRc::default());
        window.set_typed_values(ModelRc::default());
        window.set_message("Property edit closed. Reopen properties to start again.".into());
        return;
    };
    let same_draft = window.get_draft_token() == draft.token.to_string();
    if !same_draft {
        window.set_fields(ModelRc::default());
        window.set_typed_values(ModelRc::default());
    }
    window.set_draft_token(draft.token.to_string().into());
    window.set_world_settings(draft.target == PropertyTarget::World);
    let pool = matches!(draft.target, PropertyTarget::Pool(_));
    window.set_pool_settings(pool);
    let preview = match session.preview_property_edit() {
        Ok(preview) => preview,
        Err(error) => {
            window.set_message(error.into());
            return;
        }
    };
    window.set_heading(match preview.target {
        PropertyTarget::World => "World settings".into(),
        PropertyTarget::Pool(id) => format!("Pool settings · brush {id}").into(),
        PropertyTarget::Entities(_) => format!(
            "Properties · {}",
            crate::count::count(preview.count, "entity", "entities")
        )
        .into(),
    });
    show_pending(window, preview.pending);
    window.set_message("".into());
    let filter = window.get_filter().to_lowercase();
    let stored_only = window.get_stored_only();
    let world = preview.target == PropertyTarget::World;
    let mut properties = preview.properties;
    if world {
        properties.sort_by_key(|property| {
            let key = &property.field.key;
            (world_group(key), !key.eq_ignore_ascii_case("skyname"))
        });
    }
    keep_row_order(window, &mut properties, |property| {
        if world {
            world_group(&property.field.key).0
        } else {
            0
        }
    });
    let mut rows = properties
        .into_iter()
        .map(|mut property| {
            if pool {
                return ManagedFieldRow {
                    status: pool_status(&property),
                    can_remove: property.stored_count > 0,
                    field: crate::ui::property_row(property.field),
                    ..Default::default()
                };
            }
            let defaults = property
                .values
                .iter()
                .filter_map(|value| value.default.as_deref())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(" / ");
            let values = property
                .values
                .iter()
                .map(|value| value.effective.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(" / ");
            let mut status = property.field.key.clone();
            if !defaults.is_empty() {
                status += &format!(" · Default: {defaults}");
            }
            if preview.count > 1 {
                status += &format!(" · Set on {} of {}", property.stored_count, preview.count);
            }
            if property.mixed {
                status += &format!(" · Values: {values}");
            }
            for flag in &mut property.field.flags {
                if property.mixed_flags.contains(&flag.value) {
                    flag.label.push_str(" (mixed)");
                }
            }
            ManagedFieldRow {
                field: crate::ui::property_row(property.field),
                group: "".into(),
                status: status.into(),
                reset_label: if defaults.is_empty() {
                    "Use default".into()
                } else {
                    format!("Use default · {defaults}").into()
                },
                mixed: property.mixed,
                can_reset: property.can_reset,
                can_remove: property.stored_count > 0,
            }
        })
        .collect::<Vec<_>>();
    let lost_unfinished = keep_typed_values(window, &mut rows);
    if !pool {
        rows.retain(|row| {
            (!stored_only || row.can_remove)
                && format!("{} {}", row.field.label, row.field.key)
                    .to_lowercase()
                    .contains(&filter)
        });
    }
    if world {
        name_groups(&mut rows);
    }
    window.set_fields(crate::ui::keep_managed_fields(window.get_fields(), rows));
    if lost_unfinished {
        window.set_message("The value you did not finish is back to what the map has.".into());
    }
    hold_apply(window);
}

fn hold_apply(window: &PropertiesWindow) {
    if let Some(value) = window
        .get_typed_values()
        .iter()
        .find(|value| value.unfinished)
    {
        window.set_can_apply(false);
        window.set_message(format!("Correct “{}” first.", value.label).into());
    }
}

fn name_groups(rows: &mut [ManagedFieldRow]) {
    let mut group = "";
    for row in rows {
        let heading = world_group(&row.field.key).1;
        if heading != group {
            row.group = heading.into();
        }
        group = heading;
    }
}

fn world_group(key: &str) -> (u8, &'static str) {
    let key = key.to_ascii_lowercase();
    if [
        compiler::WATER_CURRENT_VELOCITY_KEY,
        compiler::WATER_DAMPING_KEY,
    ]
    .iter()
    .any(|water| key.eq_ignore_ascii_case(water))
    {
        (3, "LIQUIDS")
    } else if key.contains("detail") {
        (1, "DETAIL SPRITES")
    } else if key.starts_with("_hammerr_") {
        (2, "MATERIAL EMISSION")
    } else {
        (0, "MAP")
    }
}

fn stage(window: &PropertiesWindow, session: &mut Session, change: PropertyChange) {
    let result =
        token(window).and_then(|token| session.append_property_change(token, change.clone()));
    if result.is_ok() {
        forget_typed_values(window, &change);
    } else {
        window.set_fields(ModelRc::default());
    }
    refresh_properties(window, session);
    if let Err(error) = result {
        window.set_message(error.into());
    }
}

fn show_typed_value(
    window: &PropertiesWindow,
    value: TypedValue,
    pool: Option<(SharedString, bool)>,
) {
    let fields = window.get_fields();
    let place = fields.iter().position(|row| row.field.key == value.key);
    if let Some((place, mut row)) = place.and_then(|n| Some((n, fields.row_data(n)?))) {
        set_row_text(&mut row, value.component, &value.text);
        if let Some((status, can_remove)) = pool {
            row.status = status;
            row.can_remove = can_remove;
        }
        fields.set_row_data(place, row);
    }
    let mut values = typed_values(window);
    values.retain(|other| other.key != value.key || other.component != value.component);
    values.push(value);
    set_typed_values(window, values);
}

fn stage_typed(
    window: &PropertiesWindow,
    session: &mut Session,
    (key, component): (&str, i32),
    text: SharedString,
    change: Result<PropertyChange, String>,
) {
    let staged = change.and_then(|change| {
        session.append_property_change(token(window)?, change)?;
        session.preview_property_edit()
    });
    let refusal = staged.as_ref().err().cloned();
    let preview = staged.or_else(|_| {
        let component = usize::try_from(component).ok();
        session.drop_unfinished_value(token(window)?, key, component)?;
        session.preview_property_edit()
    });
    let mut values = typed_values(window).into_iter();
    let known = values
        .find(|value| value.key == key && value.component == component)
        .or_else(|| {
            let row = window
                .get_fields()
                .iter()
                .find(|row| row.field.key == key)?;
            Some(TypedValue {
                label: row.field.label.clone(),
                draft_text: row_text(&row, component).unwrap_or_default(),
                ..Default::default()
            })
        });
    let mut value = TypedValue {
        key: key.into(),
        component,
        text,
        unfinished: refusal.is_some(),
        ..known.unwrap_or_default()
    };
    let mut pool = None;
    if let Ok(preview) = preview {
        show_pending(window, preview.pending);
        let mut properties = preview.properties.into_iter();
        if let Some(property) = properties.find(|property| property.field.key == key) {
            if window.get_pool_settings() {
                pool = Some((pool_status(&property), property.stored_count > 0));
            }
            let row = ManagedFieldRow {
                field: crate::ui::property_row(property.field),
                ..Default::default()
            };
            value.label = row.field.label.clone();
            value.draft_text = row_text(&row, component).unwrap_or_default();
        }
    }
    show_typed_value(window, value, pool);
    if let Some(error) = refusal {
        window.set_can_apply(false);
        window.set_message(error.into());
    } else {
        window.set_message("".into());
        hold_apply(window);
    }
    window.set_shown_stamp(draft_stamp(session));
}

fn component_change(
    window: &PropertiesWindow,
    key: slint::SharedString,
    index: i32,
    value: &str,
) -> Result<PropertyChange, String> {
    let value = property_component(
        window.get_world_settings() || window.get_pool_settings(),
        &key,
        index,
        value,
    )?;
    Ok(PropertyChange::Component {
        key: key.into(),
        index: index as usize,
        value,
    })
}

fn property_component(liquids: bool, key: &str, index: i32, value: &str) -> Result<f64, String> {
    let index = usize::try_from(index).map_err(|_| "Enter a finite number".to_owned())?;
    if liquids && key.eq_ignore_ascii_case(compiler::WATER_CURRENT_VELOCITY_KEY) {
        let mut parts = ["0"; compiler::WATER_CURRENT_COMPONENTS];
        let component = parts
            .get_mut(index)
            .ok_or_else(|| format!("{key} has no component {index}"))?;
        *component = value;
        compiler::validate_water_current_velocity(Some(&parts.join(" ")))?;
    }
    value.parse().map_err(|_| "Enter a finite number".into())
}

fn with_properties<R>(
    window: &slint::Weak<PropertiesWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&PropertiesWindow, &mut Session) -> R,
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

fn with_color<R>(
    window: &slint::Weak<ColorWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&ColorWindow, &mut Session) -> R,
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

fn with_material<R>(
    window: &slint::Weak<MaterialWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&MaterialWindow, &mut Session) -> R,
) -> Option<R> {
    let window = window.upgrade()?;
    match access
        .upgrade()
        .and_then(|access| access.with_session(|session| Ok(body(&window, session))))
    {
        Ok(result) => Some(result),
        Err(error) => {
            window.set_detail(error.into());
            None
        }
    }
}

pub(crate) struct PropertyPickers {
    pub(crate) color: ColorWindow,
    pub(crate) material: MaterialWindow,
    pub(crate) sky: Rc<RefCell<Option<crate::sky_assets_ui::Controller>>>,
    detail_dictionary: DetailDictionaryWindow,
}

impl PropertyPickers {
    pub(crate) fn follow_detail_dictionary(&self, session: &Session) {
        let window = &self.detail_dictionary;
        if window.window().is_visible()
            && window.get_document_generation().parse::<u64>() != Ok(session.document_generation())
        {
            close_dictionary_window(window);
        }
    }

    pub(crate) fn hide_windows(&self, errors: &mut Vec<String>) {
        crate::ui::hide_window("Properties Color", self.color.window(), errors);
        crate::ui::hide_window("Properties Material", self.material.window(), errors);
        crate::ui::hide_window("Detail dictionary", self.detail_dictionary.window(), errors);
        match self.sky.try_borrow() {
            Ok(sky) => {
                if let Some(sky) = sky.as_ref() {
                    crate::ui::hide_window("Properties Sky", sky.window.window(), errors);
                }
            }
            Err(error) => errors.push(format!("Properties Sky is still borrowed: {error}")),
        }
    }
}

pub(crate) fn bind_properties_with_access(
    window: &PropertiesWindow,
    access: &DocumentAccess,
) -> Result<PropertyPickers, slint::PlatformError> {
    window.on_search({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_properties(&window, &access, |window, session| {
                refresh_properties(window, session)
            });
        }
    });
    window.on_edit({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key, value| {
            with_properties(&window, &access, |window, session| {
                stage(
                    window,
                    session,
                    PropertyChange::Set {
                        key: key.into(),
                        value: value.into(),
                    },
                )
            });
        }
    });
    window.on_reset({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key| {
            with_properties(&window, &access, |window, session| {
                stage(window, session, PropertyChange::Default { key: key.into() })
            });
        }
    });
    window.on_remove({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key| {
            with_properties(&window, &access, |window, session| {
                stage(window, session, PropertyChange::Remove { key: key.into() })
            });
        }
    });
    window.on_flag_edit({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key, flag, enabled| {
            with_properties(&window, &access, |window, session| match flag.parse() {
                Ok(flag) => stage(
                    window,
                    session,
                    PropertyChange::Flag {
                        key: key.into(),
                        flag,
                        enabled,
                    },
                ),
                Err(_) => window.set_message("Choose a valid flag".into()),
            });
        }
    });
    window.on_component_edit({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key, index, value| {
            with_properties(&window, &access, |window, session| {
                match component_change(window, key, index, &value) {
                    Ok(change) => stage(window, session, change),
                    Err(error) => window.set_message(error.into()),
                }
            });
        }
    });
    window.on_typed({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key, value| {
            with_properties(&window, &access, |window, session| {
                let change = PropertyChange::Set {
                    key: key.to_string(),
                    value: value.to_string(),
                };
                stage_typed(window, session, (&key, WHOLE_VALUE), value, Ok(change));
            });
        }
    });
    window.on_component_typed({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |key, index, value| {
            with_properties(&window, &access, |window, session| {
                let change = component_change(window, key.clone(), index, &value);
                stage_typed(window, session, (&key, index), value, change);
            });
        }
    });
    window.on_apply({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_properties(&window, &access, |window, session| {
                if !window.get_can_apply() {
                    return;
                }
                match token(window)
                    .and_then(|token| session.commit_property_edit(Actor::User, token))
                {
                    Ok(()) => {
                        let _ = window.hide();
                    }
                    Err(error) => window.set_message(error.into()),
                }
            });
        }
    });
    window.on_cancel({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            let Some(owner) = window.upgrade() else {
                return;
            };
            with_properties(&window, &access, |window, session| {
                if let Ok(token) = token(window) {
                    let _ = session.cancel_property_edit(token);
                }
            });
            let _ = owner.hide();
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
    let color = bind_color(window, access)?;
    let sky = crate::sky_assets_ui::bind_with_access(window, access);
    let material = bind_material(window, access)?;
    let detail_dictionary = bind_detail_dictionary(window, access)?;
    Ok(PropertyPickers {
        color,
        material,
        sky,
        detail_dictionary,
    })
}

fn close_dictionary_window(window: &DetailDictionaryWindow) {
    window.set_token("".into());
    window.set_source("".into());
    window.set_original("".into());
    if let Err(error) = window.hide() {
        window.set_status(error.to_string().into());
    }
}

fn with_dictionary<R>(
    window: &DetailDictionaryWindow,
    access: &DocumentContinuation,
    action: impl FnOnce(&mut Session, u64) -> Result<R, String>,
) -> Result<R, String> {
    let token = window
        .get_token()
        .parse()
        .map_err(|_| "Open the detail dictionary again")?;
    access
        .upgrade()?
        .with_session(|session| action(session, token))
}

fn bind_detail_dictionary(
    parent: &PropertiesWindow,
    access: &DocumentAccess,
) -> Result<DetailDictionaryWindow, slint::PlatformError> {
    let window = DetailDictionaryWindow::new()?;
    parent.on_edit_detail_dictionary({
        let (parent, access, window) =
            (parent.as_weak(), access.downgrade(), window.clone_strong());
        move || {
            if window.window().is_visible() {
                return;
            }
            with_properties(&parent, &access, |parent, session| {
                let result = session
                    .open_detail_dictionary(Actor::User)
                    .and_then(|edit| {
                        window.set_document_generation(
                            session.document_generation().to_string().into(),
                        );
                        window.set_path(edit.path.into());
                        window.set_file(edit.file.into());
                        window.set_token(edit.token.unwrap_or_default().into());
                        let text: slint::SharedString = edit.text.into();
                        window.set_source(text.clone());
                        window.set_original(text);
                        window.set_status(edit.read_only_reason.unwrap_or_default().into());
                        if let Err(error) = window.show_in_front() {
                            if let Ok(token) = window.get_token().parse() {
                                session.cancel_detail_dictionary(Actor::User, token)?;
                            }
                            return Err(error.to_string());
                        }
                        Ok(())
                    });
                if let Err(error) = result {
                    parent.set_message(error.into());
                }
            });
        }
    });
    window.on_edited({
        let (window, access) = (window.as_weak(), access.downgrade());
        move |dirty| {
            let Some(window) = window.upgrade() else {
                return;
            };
            if let Err(error) = with_dictionary(&window, &access, |session, token| {
                session.edit_detail_dictionary(token, dirty)
            }) {
                window.set_status(error.into());
            }
        }
    });
    window.on_save({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let result = with_dictionary(&window, &access, |session, token| {
                session.save_detail_dictionary(Actor::User, token, window.get_source().as_str())
            });
            match result {
                Ok(saved) => {
                    window.set_token("".into());
                    if let Some(warning) = saved.warning {
                        window.set_status(warning.into());
                    } else if let Err(error) = window.hide() {
                        window.set_status(error.to_string().into());
                    }
                }
                Err(error) => window.set_status(error.into()),
            }
        }
    });
    window.on_dismiss({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !window.get_token().is_empty()
                && let Err(error) = with_dictionary(&window, &access, |session, token| {
                    session.cancel_detail_dictionary(Actor::User, token)
                })
            {
                window.set_status(error.into());
                return;
            }
            close_dictionary_window(&window);
        }
    });
    window.on_request_close({
        let window = window.as_weak();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if !window.get_token().is_empty() && window.get_source() != window.get_original() {
                window.set_status(
                    "Choose Save dictionary to keep your edits or Cancel to discard them.".into(),
                );
            } else {
                window.invoke_dismiss();
            }
        }
    });
    window.window().on_close_requested({
        let handle = window.as_weak();
        move || {
            if let Some(window) = handle.upgrade() {
                window.invoke_request_close();
            }
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    Ok(window)
}

fn bind_color(
    parent: &PropertiesWindow,
    access: &DocumentAccess,
) -> Result<ColorWindow, slint::PlatformError> {
    let window = ColorWindow::new()?;
    crate::color_ui::bind(&window);
    crate::color_ui::bind_palette(&window, access);
    let target = Rc::new(RefCell::new(None::<(u64, String, bool)>));
    parent.on_pick_color({
        let (parent, window, access, target) = (
            parent.as_weak(),
            window.clone_strong(),
            access.downgrade(),
            target.clone(),
        );
        move |key| {
            with_properties(&parent, &access, |parent, session| {
                let result = token(parent).and_then(|token| {
                    session.check_property_draft(token)?;
                    let property = session
                        .preview_property_edit()?
                        .properties
                        .into_iter()
                        .find(|property| property.field.key == key.as_str())
                        .ok_or("Property is no longer available")?;
                    let field = property.field;
                    field.color.ok_or("Property is not a color")?;
                    crate::color_ui::load(&window, &field.kind, &field.value)?;
                    window.set_palette_property_token(token.to_string().into());
                    crate::color_ui::refresh_palette(&window, session);
                    *target.borrow_mut() = Some((token, key.into(), field.kind == "color1"));
                    window.set_field_label(field.label.into());
                    window.set_has_intensity(false);
                    window.set_message(
                        "Color applies to every target. Brightness stays unchanged.".into(),
                    );
                    window.show_in_front().map_err(|error| error.to_string())
                });
                if let Err(error) = result {
                    parent.set_message(error.into());
                }
            });
        }
    });
    window.on_apply({
        let (window, access, target, parent) = (
            window.as_weak(),
            access.downgrade(),
            target.clone(),
            parent.as_weak(),
        );
        move || {
            with_color(&window, &access, |window, session| {
                let Some(parent) = parent.upgrade() else {
                    return;
                };
                let Some((token, key, normalized)) = target.borrow().clone() else {
                    return;
                };
                let result = session.check_property_draft(token).and_then(|()| {
                    let color = crate::color_ui::read(window)?;
                    let channels = if normalized {
                        color.rgb1
                    } else {
                        color.rgb255.map(f64::from)
                    };
                    let mut changes = session.property_draft().unwrap().changes.clone();
                    for (index, value) in channels.into_iter().enumerate() {
                        changes.push(PropertyChange::Component {
                            key: key.clone(),
                            index,
                            value,
                        });
                    }
                    session.update_property_edit(token, changes)
                });
                match result {
                    Ok(()) => {
                        refresh_properties(&parent, session);
                        let _ = window.hide();
                    }
                    Err(error) => window.set_message(error.into()),
                }
            });
        }
    });
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
    window
        .window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    Ok(window)
}

fn bind_material(
    parent: &PropertiesWindow,
    access: &DocumentAccess,
) -> Result<MaterialWindow, slint::PlatformError> {
    let window = MaterialWindow::new()?;
    crate::ui::bind_material_search_input(&window);
    crate::ui::bind_material_reload_with_access(&window, access);
    let target = Rc::new(RefCell::new(None::<(u64, String)>));
    parent.on_pick_material({
        let (parent, window, access, target) = (
            parent.as_weak(),
            window.clone_strong(),
            access.downgrade(),
            target.clone(),
        );
        move |key| {
            with_properties(&parent, &access, |parent, session| {
                let result = token(parent).and_then(|token| {
                    session.check_property_draft(token)?;
                    let property = session
                        .preview_property_edit()?
                        .properties
                        .into_iter()
                        .find(|property| property.field.key == key.as_str())
                        .ok_or("Property is no longer available")?;
                    *target.borrow_mut() = Some((token, key.into()));
                    window.set_material(property.field.value.into());
                    window.set_filter("".into());
                    window.set_group("used".into());
                    window.set_loaded(0);
                    crate::ui::refresh_material_catalog(&window, session);
                    crate::ui::refresh_material_window(&window, session);
                    window.show_in_front().map_err(|error| error.to_string())
                });
                if let Err(error) = result {
                    parent.set_message(error.into());
                }
            });
        }
    });
    window.on_search({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_material(&window, &access, |window, session| {
                crate::ui::refresh_material_catalog(window, session)
            });
        }
    });
    window.on_load_more({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_material(&window, &access, |window, session| {
                crate::ui::load_more_materials(window, session)
            });
        }
    });
    window.on_preview_material({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_material(&window, &access, |window, session| {
                crate::ui::refresh_material_window(window, session)
            });
        }
    });
    window.on_toggle_favorite({
        let (window, access) = (window.as_weak(), access.downgrade());
        move || {
            with_material(&window, &access, |window, session| {
                if let Err(error) =
                    session.favorite_material(&window.get_material(), !window.get_favorite())
                {
                    window.set_detail(error.into());
                }
                crate::ui::refresh_material_catalog(window, session);
            });
        }
    });
    window.on_use_material({
        let (window, access, target, parent) = (
            window.as_weak(),
            access.downgrade(),
            target.clone(),
            parent.as_weak(),
        );
        move || {
            with_material(&window, &access, |window, session| {
                let Some(parent) = parent.upgrade() else {
                    return;
                };
                let Some((token, key)) = target.borrow().clone() else {
                    return;
                };
                if !crate::ui::review_material_choice(window, session) {
                    return;
                }
                match session.append_property_change(
                    token,
                    PropertyChange::Set {
                        key,
                        value: window.get_material().into(),
                    },
                ) {
                    Ok(()) => {
                        refresh_properties(&parent, session);
                        let _ = window.hide();
                    }
                    Err(error) => window.set_detail(error.into()),
                }
            });
        }
    });
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
    window
        .window()
        .on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    Ok(window)
}

pub(crate) fn parse_class_names(value: &str) -> Result<Option<Vec<String>>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    let names = value
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return Err(
            "Classes (any exact) needs one full classname per line, or clear the field".into(),
        );
    }
    Ok(Some(names))
}

fn filter(window: &ReportWindow) -> Result<ObjectFilter, String> {
    let within = if window.get_limit_bounds() {
        let fields = [
            window.get_min_x(),
            window.get_min_y(),
            window.get_min_z(),
            window.get_max_x(),
            window.get_max_y(),
            window.get_max_z(),
        ];
        let values = fields
            .iter()
            .map(|value| {
                value
                    .parse::<f64>()
                    .map_err(|_| "Region coordinates must be numbers".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        Some([
            [values[0], values[1], values[2]],
            [values[3], values[4], values[5]],
        ])
    } else {
        None
    };
    fn text(value: slint::SharedString) -> Option<String> {
        (!value.is_empty()).then(|| value.to_string())
    }
    Ok(ObjectFilter {
        query: text(window.get_query()),
        classname: text(window.get_classname()),
        classnames: parse_class_names(window.get_classnames().as_str())?,
        exact_class: window.get_exact_class(),
        targetname: text(window.get_targetname()),
        material: text(window.get_material()),
        kind: [
            None,
            Some("solid"),
            Some("entity"),
            Some("point_entity"),
            Some("brush_entity"),
        ]
        .get(window.get_kind() as usize)
        .copied()
        .flatten()
        .map(str::to_owned),
        hidden: match window.get_visibility() {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        },
        within,
    })
}

pub fn refresh_report(window: &ReportWindow, session: &Session) {
    match filter(window).and_then(|filter| session.object_report(&filter)) {
        Ok(rows) => {
            let selected = selected_owners(session);
            window.set_message("".into());
            window.set_generation(session.document_generation().to_string().into());
            window.set_revision(session.document().revision().to_string().into());
            window.set_summary(crate::count::count(rows.len(), "match", "matches").into());
            window.set_rows(keep_rows(
                &window.get_rows(),
                rows.into_iter()
                    .map(|row| ObjectReportRow {
                        id: row.id.clone().into(),
                        label: if !row.targetname.is_empty() {
                            row.targetname.clone().into()
                        } else if row.classname.is_empty() {
                            "World brush".into()
                        } else {
                            crate::inspector::title(&row.classname).into()
                        },
                        kind: crate::ui::object_icon(&row.classname, row.kind != "point_entity")
                            .into(),
                        hidden: row.hidden,
                        selected: selected.contains(&row.id),
                        detail: [
                            row.classname.clone(),
                            row.id.clone(),
                            row.materials.join(", "),
                        ]
                        .into_iter()
                        .chain((row.hidden_brushes > 0).then(|| {
                            crate::count::count(
                                row.hidden_brushes,
                                "hidden brush",
                                "hidden brushes",
                            )
                        }))
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                        .into(),
                    })
                    .collect::<Vec<_>>(),
            ));
        }
        Err(error) => {
            window.set_rows(ModelRc::default());
            window.set_summary("Invalid region or filter".into());
            window.set_message(error.into());
        }
    }
}

fn chosen_mode(window: &ReportWindow) -> SelectMode {
    match window.get_selection_mode() {
        1 => SelectMode::Add,
        2 => SelectMode::Remove,
        3 => SelectMode::Toggle,
        _ => SelectMode::Replace,
    }
}

fn ensure_results_current(window: &ReportWindow, session: &Session) -> Result<(), String> {
    if window.get_generation() == session.document_generation().to_string()
        && window.get_revision() == session.document().revision().to_string()
    {
        Ok(())
    } else {
        Err("Map changed; refresh results before selecting".into())
    }
}

fn selected_owners(session: &Session) -> BTreeSet<String> {
    let document = session.document();
    session
        .selected_ids()
        .into_iter()
        .flat_map(|id| {
            let owner = match id {
                map_core::ObjectId::Solid(solid) => document.owner_of_solid(solid),
                map_core::ObjectId::Entity(_) => None,
            };
            std::iter::once(id).chain(owner)
        })
        .map(crate::identity::id_string)
        .collect()
}

fn with_report<R>(
    window: &slint::Weak<ReportWindow>,
    access: &DocumentContinuation,
    body: impl FnOnce(&ReportWindow, &mut Session) -> R,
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

pub fn bind_report_with_access(window: &ReportWindow, access: &DocumentAccess) {
    let access = access.downgrade();
    window.on_search({
        let (window, access) = (window.as_weak(), access.clone());
        move || {
            with_report(&window, &access, |window, session| {
                refresh_report(window, session);
            });
        }
    });
    window.on_select_result({
        let (window, access) = (window.as_weak(), access.clone());
        let picks = RefCell::new(ListPicks::default());
        move |id, control, shift| {
            with_report(&window, &access, |window, session| {
                let rows: Vec<String> = window.get_rows().iter().map(|row| row.id.into()).collect();
                let (ids, mode) = picks.borrow_mut().pick(
                    &rows,
                    &id,
                    Gesture::from_keys(control, shift),
                    chosen_mode(window),
                );
                let result = ensure_results_current(window, session)
                    .and_then(|()| parse_ids(&ids))
                    .and_then(|ids| session.select_listed(&ids, mode));
                window.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    window.on_frame_result({
        let (window, access) = (window.as_weak(), access.clone());
        move |id| {
            with_report(&window, &access, |window, session| {
                let result = ensure_results_current(window, session)
                    .and_then(|()| parse_id(&id))
                    .and_then(|id| session.select(&[id], SelectMode::Replace))
                    .and_then(|()| session.frame_selection(Actor::User, window.get_aspect()));
                window.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    window.on_select_all({
        let (window, access) = (window.as_weak(), access.clone());
        move |frame| {
            with_report(&window, &access, |window, session| {
                let mode = chosen_mode(window);
                let result = filter(window).and_then(|filter| {
                    session.select_report(Actor::User, &filter, mode, frame, window.get_aspect())
                });
                window.set_message(
                    result
                        .map(|count| format!("Selected {count} matching objects"))
                        .unwrap_or_else(|error| error)
                        .into(),
                );
            });
        }
    });
    window.on_visibility_action({
        let (window, access) = (window.as_weak(), access.clone());
        move |action| {
            with_report(&window, &access, |window, session| {
                let ids = session.selected_ids();
                let result = session.set_visibility(Actor::User, &action, &ids);
                refresh_report(window, session);
                window.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    window.on_cancel({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                let _ = window.hide();
            }
        }
    });
}
