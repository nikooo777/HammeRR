use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use slint::{ComponentHandle as _, Model, ModelRc, VecModel};

use crate::kept_rows::keep_rows;
use crate::list_picks::{Gesture, ListPicks, parse_ids};
use crate::runtime::DocumentAccess;
use crate::session::{ObjectFilter, ObjectReport, SelectMode, Session};
use crate::{AppWindow, OutlinerRow};

const GROUP_ROWS: usize = 500;
const WORLD: &str = "world";

fn member_icon(member: &ObjectReport) -> &'static str {
    super::entities::object_icon(&member.classname, member.kind != "point_entity")
}

fn group_row(
    key: &str,
    label: &str,
    members: &[&ObjectReport],
    open: bool,
    selected: &BTreeSet<map_core::ObjectId>,
) -> OutlinerRow {
    OutlinerRow {
        depth: 0,
        key: key.into(),
        label: label.into(),
        detail: members.len().to_string().into(),
        expandable: true,
        expanded: open,
        selected: members
            .iter()
            .any(|member| selected.contains(&member.object)),
        object: false,
        kind: members
            .first()
            .map_or("point", |member| member_icon(member))
            .into(),
    }
}

fn object_row(member: &ObjectReport, selected: &BTreeSet<map_core::ObjectId>) -> OutlinerRow {
    let (label, detail) = if member.targetname.is_empty() {
        (
            member.id.clone(),
            member.materials.first().cloned().unwrap_or_default(),
        )
    } else {
        (member.targetname.clone(), member.id.clone())
    };
    OutlinerRow {
        depth: 1,
        key: member.id.clone().into(),
        label: label.into(),
        detail: detail.into(),
        expandable: false,
        expanded: false,
        selected: selected.contains(&member.object),
        object: true,
        kind: member_icon(member).into(),
    }
}

fn note_row(label: String) -> OutlinerRow {
    OutlinerRow {
        depth: 1,
        key: Default::default(),
        label: label.into(),
        detail: Default::default(),
        expandable: false,
        expanded: false,
        selected: false,
        object: false,
        kind: Default::default(),
    }
}

fn rebuild(app: &AppWindow, session: &Session, toggle: Option<&str>) {
    let mut expanded: BTreeSet<String> = app
        .get_outliner_rows()
        .iter()
        .filter(|row| row.expandable && row.expanded)
        .map(|row| row.key.to_string())
        .collect();
    if let Some(key) = toggle
        && !expanded.remove(key)
    {
        expanded.insert(key.to_owned());
    }
    let query = app.get_outliner_filter().trim().to_owned();
    let filtering = !query.is_empty();
    let filter = ObjectFilter {
        query: filtering.then_some(query),
        ..ObjectFilter::default()
    };
    let objects = match session.object_report(&filter) {
        Ok(objects) => objects,
        Err(error) => {
            app.set_outliner_rows(ModelRc::new(VecModel::from(vec![note_row(error)])));
            return;
        }
    };
    let document = session.document();
    let selected: BTreeSet<_> = session
        .selected_ids()
        .into_iter()
        .flat_map(|id| {
            let owner = match id {
                map_core::ObjectId::Solid(solid) => document.owner_of_solid(solid),
                map_core::ObjectId::Entity(_) => None,
            };
            std::iter::once(id).chain(owner)
        })
        .collect();
    let mut world = Vec::new();
    let mut classes: BTreeMap<&str, Vec<&ObjectReport>> = BTreeMap::new();
    for object in &objects {
        if object.kind == "solid" {
            world.push(object);
        } else {
            classes
                .entry(object.classname.as_str())
                .or_default()
                .push(object);
        }
    }
    let class_keys: Vec<(String, &str)> = classes
        .keys()
        .map(|class| (format!("class:{class}"), *class))
        .collect();
    let groups = std::iter::once((WORLD.to_owned(), "World brushes", world.as_slice()))
        .chain(
            class_keys
                .iter()
                .map(|(key, class)| (key.clone(), *class, classes[class].as_slice())),
        )
        .filter(|(_, _, members)| !members.is_empty());
    let mut rows = Vec::new();
    for (key, label, members) in groups {
        let chosen = expanded.contains(&key);
        rows.push(group_row(&key, label, members, chosen, &selected));
        if filtering || chosen {
            rows.extend(
                members
                    .iter()
                    .take(GROUP_ROWS)
                    .map(|member| object_row(member, &selected)),
            );
            if members.len() > GROUP_ROWS {
                rows.push(note_row(format!(
                    "{} more · refine the filter",
                    members.len() - GROUP_ROWS
                )));
            }
        }
    }
    if rows.is_empty() {
        rows.push(note_row(if filtering {
            "No matching objects".to_owned()
        } else {
            "The map is empty".to_owned()
        }));
    }
    app.set_outliner_rows(keep_rows(&app.get_outliner_rows(), rows));
}

pub(super) fn refresh(app: &AppWindow, session: &Session) {
    if app.get_outliner_visible() {
        rebuild(app, session, None);
    }
}

pub(super) fn bind(app: &AppWindow, access: &DocumentAccess) {
    app.on_outliner_refresh({
        let callback = super::admission::SessionCallback::new(app, access);
        move || callback.input(|app, session| rebuild(&app, session, None))
    });
    app.on_outliner_toggle({
        let callback = super::admission::SessionCallback::new(app, access);
        move |key| callback.input(|app, session| rebuild(&app, session, Some(&key)))
    });
    app.on_outliner_menu({
        let app = app.as_weak();
        move |id, x, y| {
            let Some(shown) = app.upgrade() else { return };
            if !id.is_empty() {
                shown.invoke_outliner_pick(id, false, false);
            }
            shown.set_overlay_at_pointer(0);
            super::input::after_selection(&shown, move |app| app.invoke_show_menu_at(x, y));
        }
    });
    app.on_outliner_pick({
        let callback = super::admission::SessionCallback::new(app, access);
        let picks = RefCell::new(ListPicks::default());
        move |id, control, shift| {
            callback.input(|app, session| {
                let gesture = Gesture::from_keys(control, shift);
                let rows: Vec<String> = app
                    .get_outliner_rows()
                    .iter()
                    .filter(|row| row.object)
                    .map(|row| row.key.into())
                    .collect();
                let (ids, mode) = picks
                    .borrow_mut()
                    .pick(&rows, &id, gesture, SelectMode::Replace);
                let result = if gesture == Gesture::Plain {
                    super::palette::pick_object(&app, session, &id)
                } else {
                    parse_ids(&ids).and_then(|ids| session.select_listed(&ids, mode))
                };
                if let Err(error) = result {
                    app.set_message(error.into());
                }
                rebuild(&app, session, None);
            });
        }
    });
}
