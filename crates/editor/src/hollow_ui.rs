use std::collections::BTreeSet;
use std::rc::Rc;

use map_core::{
    hollow::{PassageSize, Passages, Spec},
    surface::FaceId,
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::count::count;
use crate::docked_tool::{
    Link, face_label, has_same_selection, number, optional_number, selection_stamp,
};
use crate::runtime::DocumentAccess;
use crate::session::{
    Actor, Session,
    hollowing::{HollowSelection, Preview},
};
use crate::{AppWindow, HollowTool, OpeningRow, PassageRow};

const SELECTIONS: [HollowSelection; 6] = [
    HollowSelection::Objects,
    HollowSelection::Floors,
    HollowSelection::Ceilings,
    HollowSelection::Walls,
    HollowSelection::Slopes,
    HollowSelection::Interior,
];

fn key(face: FaceId) -> String {
    format!("{}:{}", face.solid, face.side)
}

fn openings(tool: &HollowTool) -> Result<BTreeSet<FaceId>, String> {
    tool.get_faces()
        .iter()
        .filter(|face| face.open)
        .map(|face| {
            let (solid, side) = face.key.split_once(':').ok_or("Invalid opening face")?;
            Ok(FaceId {
                solid: solid.parse().map_err(|_| "Invalid opening brush")?,
                side: side.parse().map_err(|_| "Invalid opening side")?,
            })
        })
        .collect()
}

fn dimensions(row: &PassageRow) -> Result<PassageSize, String> {
    Ok(PassageSize {
        width: optional_number(&row.opening_width, "passage width")?,
        height: optional_number(&row.opening_height, "passage height")?,
        offset: optional_number(&row.offset, "passage offset")?.unwrap_or(0.0),
        sill: optional_number(&row.sill, "passage sill")?.unwrap_or(0.0),
    })
}

fn brush_pair(row: &PassageRow) -> Result<[u32; 2], String> {
    let brush = |id: &str| id.parse().map_err(|_| "Invalid passage brush.".to_owned());
    Ok([brush(&row.from_brush)?, brush(&row.to_brush)?])
}

fn passage_settings(tool: &HollowTool) -> Result<Passages, String> {
    let rows = tool.get_passages();
    let mut settings = Passages {
        common: dimensions(&rows.row_data(0).ok_or("Select the brushes to connect.")?)?,
        ..Default::default()
    };
    for row in rows.iter().skip(1).filter(|row| row.separate) {
        let pair = brush_pair(&row)?;
        let size =
            dimensions(&row).map_err(|e| format!("Brushes {} and {}: {e}", pair[0], pair[1]))?;
        settings.customize(pair, size).map_err(|e| e.to_string())?;
    }
    Ok(settings)
}

fn passage_row(size: PassageSize) -> PassageRow {
    let field = |value: Option<f64>| value.map(|v| v.to_string()).unwrap_or_default().into();
    PassageRow {
        opening_width: field(size.width),
        opening_height: field(size.height),
        offset: field((size.offset != 0.0).then_some(size.offset)),
        sill: field((size.sill != 0.0).then_some(size.sill)),
        ..Default::default()
    }
}

fn refresh_passages(tool: &HollowTool, preview: Option<&Preview>, replace: bool) {
    let plan = preview.and_then(|p| {
        p.spec
            .passages
            .as_ref()
            .map(|settings| (settings, &p.result.passages))
    });
    if !replace
        && plan.is_none_or(|(_, contacts)| {
            tool.get_passages()
                .iter()
                .skip(1)
                .map(|row| brush_pair(&row))
                .eq(contacts.iter().map(|p| Ok(p.pair())))
        })
    {
        return;
    }
    let mut names = vec!["Shared".into()];
    let mut rows = vec![passage_row(
        plan.map(|(settings, _)| settings.common)
            .unwrap_or_default(),
    )];
    if let Some((settings, contacts)) = plan {
        for contact in contacts {
            let pair @ [from, to] = contact.pair();
            let custom = settings.overrides.get(&pair);
            names.push(format!("Brush {from} → {to}").into());
            rows.push(PassageRow {
                from_brush: from.to_string().into(),
                to_brush: to.to_string().into(),
                separate: custom.is_some(),
                ..passage_row(*custom.unwrap_or(&settings.common))
            });
        }
    }
    tool.set_passage_index(0);
    tool.set_passage_names(ModelRc::new(VecModel::from(names)));
    tool.set_passages(ModelRc::new(VecModel::from(rows)));
}

fn spec(tool: &HollowTool) -> Result<Spec, String> {
    Ok(Spec {
        thickness: number(&tool.get_thickness(), "wall thickness")?,
        outward: tool.get_direction() == 1,
        open_faces: openings(tool)?,
        passages: tool
            .get_cut_passages()
            .then(|| passage_settings(tool))
            .transpose()?,
    })
}

pub fn open(tool: &HollowTool, session: &mut Session) {
    tool.set_source("".into());
    tool.set_select_after(0);
    refresh(tool, session);
}

fn refresh(tool: &HollowTool, session: &mut Session) {
    let source = selection_stamp(session);
    let unchanged = tool.get_source() == source;
    if !unchanged {
        if let Ok(token) = tool.get_token().parse::<u64>() {
            let _ = session.cancel_hollow(token);
        }
        tool.set_message("".into());
    }
    tool.set_stamp(session.hollow_stamp().into());
    let preview = session.hollow_preview();
    let same_selection = has_same_selection(&tool.get_source(), &source);
    let incoming = preview.filter(|p| Some(p.token) != token(tool).ok());
    refresh_passages(tool, preview, incoming.is_some() || !same_selection);
    let chosen = if let Some(new) = incoming {
        tool.set_preview_due(false);
        tool.set_message("".into());
        tool.set_thickness(new.spec.thickness.to_string().into());
        tool.set_direction(i32::from(new.spec.outward));
        tool.set_cut_passages(new.spec.passages.is_some());
        new.spec.open_faces.clone()
    } else if same_selection {
        match openings(tool) {
            Ok(chosen) => chosen,
            Err(error) => {
                tool.set_ready(false);
                tool.set_preview_due(false);
                tool.set_message(error.into());
                return;
            }
        }
    } else {
        tool.set_cut_passages(false);
        BTreeSet::new()
    };
    let faces = session.hollow_faces().unwrap_or_else(|error| {
        tool.set_message(error.into());
        Vec::new()
    });
    let mut rows = Vec::with_capacity(faces.len());
    for brush in faces.chunk_by(|a, b| a.id.solid == b.id.solid) {
        for (index, face) in brush.iter().enumerate() {
            rows.push(OpeningRow {
                key: key(face.id).into(),
                heading: if index == 0 && brush.len() < faces.len() {
                    format!("Brush {}", face.id.solid).into()
                } else {
                    Default::default()
                },
                label: face_label(None, face.id.side, Some(face.normal)).into(),
                open: chosen.contains(&face.id),
            });
        }
    }
    if !unchanged && preview.is_none() && !rows.is_empty() {
        tool.set_preview_due(true);
    }
    tool.set_source(source.into());
    tool.set_faces(Rc::new(VecModel::from(rows)).into());
    let Some(preview) = preview else {
        tool.set_token("".into());
        tool.set_ready(false);
        tool.set_cavity(0);
        tool.set_opening(0);
        tool.set_rooms(ModelRc::default());
        tool.set_views(ModelRc::default());
        tool.set_summary("".into());
        return;
    };
    tool.set_token(preview.token.to_string().into());
    tool.set_ready(spec(tool).is_ok_and(|request| request == preview.spec));
    let result = &preview.result;
    let errors = SELECTIONS
        .into_iter()
        .map(|choice| choice.faces(result).err().unwrap_or_default().into());
    tool.set_selection_errors(ModelRc::new(VecModel::from_iter(errors)));
    let rooms = result
        .cavities
        .iter()
        .map(|room| format!("Brush {}", room.source).into());
    let views = result.cavities.iter().map(|room| {
        let labels = room.openings.iter().map(|opening| match opening.to_brush {
            Some(id) => format!("To brush {id}").into(),
            None => format!("Face {}", opening.side).into(),
        });
        ModelRc::new(VecModel::from_iter(
            std::iter::once("Room view".into()).chain(labels),
        ))
    });
    let rooms = ModelRc::new(VecModel::from_iter(rooms));
    let views = ModelRc::new(VecModel::from_iter(views));
    if !same_selection || !tool.get_rooms().iter().eq(rooms.iter()) {
        tool.set_cavity(0);
        tool.set_opening(0);
    } else {
        let room = tool.get_cavity() as usize;
        let opening = tool.get_opening() as usize;
        let target = |choices: ModelRc<ModelRc<slint::SharedString>>| {
            choices.row_data(room)?.row_data(opening)
        };
        if target(tool.get_views()) != target(views.clone()) {
            tool.set_opening(0);
        }
    }
    tool.set_rooms(rooms);
    tool.set_views(views);
    let mut summary = format!(
        "{} → {}",
        count(result.sources, "brush", "brushes"),
        count(result.brushes.len(), "wall", "walls")
    );
    match result.passages.as_slice() {
        [] => {}
        [p] => summary.push_str(&format!(
            "\nPassage {} × {} units",
            crate::components_ui::number(p.width),
            crate::components_ui::number(p.height)
        )),
        passages => summary.push_str(&format!(
            "\n{}",
            count(passages.len(), "passage", "passages")
        )),
    }
    tool.set_summary(summary.into());
}

pub fn refresh_changed(tool: &HollowTool, session: &mut Session) {
    if tool.get_stamp() != session.hollow_stamp() || tool.get_source() != selection_stamp(session) {
        refresh(tool, session);
    }
}

fn show_new_sources(tool: &HollowTool, session: &mut Session) {
    refresh(tool, session);
    if tool.get_ready() {
        tool.set_ready(false);
        tool.set_preview_due(true);
    }
}

fn edited(tool: &HollowTool) {
    tool.set_ready(false);
    tool.set_message("".into());
    tool.set_preview_due(true);
}

fn set_openings(tool: &HollowTool, chosen: BTreeSet<FaceId>) {
    let keys = chosen.into_iter().map(key).collect::<BTreeSet<_>>();
    let faces = tool.get_faces();
    for (index, mut row) in faces.iter().enumerate() {
        let open = keys.contains(row.key.as_str());
        if row.open != open {
            row.open = open;
            faces.set_row_data(index, row);
        }
    }
    edited(tool);
}

fn choose_opening(tool: &HollowTool, key: &str) {
    let faces = tool.get_faces();
    for (index, mut row) in faces.iter().enumerate() {
        if row.key == key {
            row.open = !row.open;
            faces.set_row_data(index, row);
        }
    }
    edited(tool);
}

fn preview(tool: &HollowTool, session: &mut Session) -> Result<(), String> {
    let ids = session.selected_ids();
    let spec = spec(tool)?;
    if session
        .hollow_preview()
        .is_some_and(|shown| shown.spec == spec)
    {
        return Ok(());
    }
    let token = session.preview_hollow(&ids, spec, false, &session.hollow_stamp())?;
    tool.set_token(token.to_string().into());
    Ok(())
}

fn token(tool: &HollowTool) -> Result<u64, String> {
    tool.get_token()
        .parse::<u64>()
        .map_err(|_| "Select the brushes to hollow.".to_string())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<HollowTool>();
    tool.on_separate_passage({
        let link = link.clone();
        move |index, separate| {
            link.with(|app, _| {
                let tool = &app.global::<HollowTool>();
                let rows = tool.get_passages();
                let index = index as usize;
                if let (Some(pair), Some(common)) = (rows.row_data(index), rows.row_data(0)) {
                    rows.set_row_data(
                        index,
                        PassageRow {
                            from_brush: pair.from_brush,
                            to_brush: pair.to_brush,
                            separate,
                            ..common
                        },
                    );
                    if rows.row_count() == 2 && !separate {
                        tool.set_passage_index(0);
                    }
                    edited(tool);
                }
            });
        }
    });
    tool.on_close_openings({
        let link = link.clone();
        move || {
            link.with(|app, _| set_openings(&app.global::<HollowTool>(), BTreeSet::new()));
        }
    });
    tool.on_open_shared({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<HollowTool>();
                if tool.get_source() != selection_stamp(session)
                    || tool.get_stamp() != session.hollow_stamp()
                {
                    refresh(tool, session);
                    tool.set_message(
                        "The selection or preview changed. Check the faces and try again.".into(),
                    );
                    return;
                }
                let result = openings(tool).and_then(|mut chosen| {
                    session.add_shared_hollow_openings(&session.selected_ids(), &mut chosen)?;
                    Ok(chosen)
                });
                match result {
                    Ok(chosen) => set_openings(tool, chosen),
                    Err(error) => tool.set_message(error.into()),
                }
            });
        }
    });
    tool.on_choose_opening({
        let link = link.clone();
        move |key| {
            link.with(|app, _| choose_opening(&app.global::<HollowTool>(), &key));
        }
    });
    tool.on_edited({
        let link = link.clone();
        move || {
            link.with(|app, _| edited(&app.global::<HollowTool>()));
        }
    });
    tool.on_preview_edit({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<HollowTool>();
                if tool.get_source() != selection_stamp(session)
                    || token(tool).ok() != session.hollow_preview().map(|p| p.token)
                {
                    show_new_sources(tool, session);
                    return;
                }
                let result = preview(tool, session);
                refresh(tool, session);
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_look_inside({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<HollowTool>();
                if !tool.get_ready() {
                    return;
                }
                let result = token(tool).and_then(|token| {
                    let opening = (tool.get_opening() as usize).checked_sub(1);
                    session.look_inside_hollow(token, tool.get_cavity() as usize, opening)
                });
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = &app.global::<HollowTool>();
                if !tool.get_ready() || !tool.get_selection_error().is_empty() {
                    return false;
                }
                let Some(&selection) = SELECTIONS.get(tool.get_select_after() as usize) else {
                    tool.set_message("Choose what to select after creating the walls.".into());
                    return false;
                };
                match token(tool)
                    .and_then(|token| session.commit_hollow(Actor::User, token, selection))
                {
                    Ok(_) => true,
                    Err(error) => {
                        refresh(tool, session);
                        tool.set_message(error.into());
                        false
                    }
                }
            });
            if applied == Some(true) {
                link.finish();
            }
        }
    });
    tool.on_cancel({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<HollowTool>();
                if let Ok(token) = token(tool) {
                    let _ = session.cancel_hollow(token);
                }
            });
            link.finish();
        }
    });
}
