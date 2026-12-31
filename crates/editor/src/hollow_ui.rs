use std::collections::BTreeSet;
use std::rc::Rc;

use map_core::{
    hollow::{PassageSize, Spec},
    surface::FaceId,
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::count::count;
use crate::docked_tool::{
    Link, face_label, has_same_selection, number, optional_number, selection_stamp,
};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::{AppWindow, HollowTool, OpeningRow};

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

fn spec(tool: &HollowTool) -> Result<Spec, String> {
    Ok(Spec {
        thickness: number(&tool.get_thickness(), "wall thickness")?,
        outward: tool.get_direction() == 1,
        open_faces: openings(tool)?,
        passages: if tool.get_cut_passages() {
            Some(PassageSize {
                width: optional_number(&tool.get_passage_width(), "passage width")?,
                height: optional_number(&tool.get_passage_height(), "passage height")?,
            })
        } else {
            None
        },
    })
}

pub fn open(tool: &HollowTool, session: &mut Session) {
    tool.set_source("".into());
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
    let chosen = if let Some(new) = preview.filter(|p| Some(p.token) != token(tool).ok()) {
        tool.set_preview_due(false);
        tool.set_message("".into());
        tool.set_thickness(new.spec.thickness.to_string().into());
        tool.set_direction(i32::from(new.spec.outward));
        tool.set_cut_passages(new.spec.passages.is_some());
        if let Some(size) = new.spec.passages {
            let field =
                |value: Option<f64>| value.map(|v| v.to_string()).unwrap_or_default().into();
            tool.set_passage_width(field(size.width));
            tool.set_passage_height(field(size.height));
        }
        new.spec.open_faces.clone()
    } else if has_same_selection(&tool.get_source(), &source) {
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
        tool.set_views(ModelRc::default());
        tool.set_summary("".into());
        return;
    };
    tool.set_token(preview.token.to_string().into());
    tool.set_ready(spec(tool).is_ok_and(|request| request == preview.spec));
    let result = &preview.result;
    tool.set_cavity(tool.get_cavity().clamp(1, result.cavities.len() as i32));
    tool.set_opening(0);
    let views = result.cavities.iter().map(|room| {
        let labels = room.openings.iter().map(|opening| match opening.to_brush {
            Some(id) => format!("To brush {id}").into(),
            None => format!("Face {}", opening.side).into(),
        });
        ModelRc::new(VecModel::from_iter(
            std::iter::once("Room view".into()).chain(labels),
        ))
    });
    tool.set_views(ModelRc::new(VecModel::from_iter(views)));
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
    let stamp = session.hollow_stamp();
    let token = session.preview_hollow(&ids, spec(tool)?, false, &stamp)?;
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
                if tool.get_source() != selection_stamp(session) {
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
                    session.look_inside_hollow(
                        token,
                        tool.get_cavity().saturating_sub(1) as usize,
                        opening,
                    )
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
                if !tool.get_ready() {
                    return false;
                }
                match token(tool).and_then(|token| session.commit_hollow(Actor::User, token)) {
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
