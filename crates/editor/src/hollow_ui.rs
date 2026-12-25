use std::collections::BTreeSet;
use std::rc::Rc;

use map_core::surface::FaceId;
use slint::{ComponentHandle, Model, VecModel};

use crate::docked_tool::{Link, has_same_selection, selection_stamp};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::{AppWindow, HollowTool, OpeningRow};

const SLOPED: &str = "Sloped face";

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

fn preview_openings(preview: &serde_json::Value) -> BTreeSet<FaceId> {
    preview["open_faces"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|face| FaceId {
            solid: face["solid"].as_u64().unwrap() as u32,
            side: face["side"].as_u64().unwrap() as u32,
        })
        .collect()
}

fn direction(normal: glam::DVec3) -> &'static str {
    if normal.z > 0.999 {
        "Top (+Z)"
    } else if normal.z < -0.999 {
        "Bottom (−Z)"
    } else if normal.x > 0.999 {
        "Right (+X)"
    } else if normal.x < -0.999 {
        "Left (−X)"
    } else if normal.y > 0.999 {
        "Back (+Y)"
    } else if normal.y < -0.999 {
        "Front (−Y)"
    } else {
        SLOPED
    }
}

fn face_label(face: &editor_core::session::hollowing::OpeningFace, multiple: bool) -> String {
    let direction = direction(face.normal);
    if multiple {
        format!("Brush {} · {direction}", face.id.solid)
    } else if direction == SLOPED {
        format!("{direction} {}", face.id.side)
    } else {
        direction.into()
    }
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
    let report = session.hollow_state();
    tool.set_stamp(session.hollow_stamp().into());
    let preview = &report["preview"];
    let token = preview["token"].as_str().unwrap_or_default();
    let mut chosen = if has_same_selection(&tool.get_source(), &source) {
        openings(tool).unwrap_or_default()
    } else {
        BTreeSet::new()
    };
    if !token.is_empty() && tool.get_token() != token {
        tool.set_message("".into());
        tool.set_thickness(preview["thickness"].as_f64().unwrap().to_string().into());
        tool.set_direction(i32::from(preview["outward"].as_bool().unwrap()));
        chosen = preview_openings(preview);
    }
    let faces = if session.can_clip_selection() {
        session.hollow_faces().unwrap_or_else(|error| {
            tool.set_message(error.into());
            Vec::new()
        })
    } else {
        Vec::new()
    };
    let multiple = faces
        .iter()
        .map(|face| face.id.solid)
        .collect::<BTreeSet<_>>()
        .len()
        > 1;
    let rows = faces
        .iter()
        .map(|face| OpeningRow {
            key: key(face.id).into(),
            label: face_label(face, multiple).into(),
            open: chosen.contains(&face.id),
        })
        .collect::<Vec<_>>();
    if !unchanged && preview.is_null() && !rows.is_empty() {
        tool.set_preview_due(true);
    }
    tool.set_source(source.into());
    tool.set_faces(Rc::new(VecModel::from(rows)).into());
    tool.set_token(token.into());
    tool.set_ready(
        !preview.is_null()
            && tool.get_thickness().trim().parse::<f64>().ok() == preview["thickness"].as_f64()
            && (tool.get_direction() == 1) == preview["outward"].as_bool().unwrap_or(false)
            && openings(tool).is_ok_and(|faces| faces == preview_openings(preview)),
    );
    tool.set_cavities(
        preview["result"]["cavities"]
            .as_array()
            .map_or(0, |cavities| cavities.len()) as i32,
    );
    tool.set_cavity(tool.get_cavity().clamp(1, tool.get_cavities().max(1)));
    tool.set_summary(if preview.is_null() {
        "".into()
    } else {
        format!(
            "{} → {}",
            crate::count::count(
                preview["result"]["sources"].as_u64().unwrap_or_default() as usize,
                "brush",
                "brushes"
            ),
            crate::count::count(
                preview["result"]["brushes"].as_array().unwrap().len(),
                "wall",
                "walls"
            )
        )
        .into()
    });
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

fn close_openings(tool: &HollowTool) {
    let rows = tool
        .get_faces()
        .iter()
        .map(|mut row| {
            row.open = false;
            row
        })
        .collect::<Vec<_>>();
    tool.set_faces(Rc::new(VecModel::from(rows)).into());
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

fn remember_draft(tool: &HollowTool, session: &Session) {
    tool.set_token(
        session.hollow_state()["preview"]["token"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
}

fn preview(tool: &HollowTool, session: &mut Session) -> Result<(), String> {
    let ids = session.selected_ids();
    let thickness = tool
        .get_thickness()
        .trim()
        .parse::<f64>()
        .map_err(|_| "Enter the wall thickness as a number.".to_string())?;
    let open_faces = openings(tool)?;
    let stamp = session.hollow_stamp();
    session.preview_hollow(
        &ids,
        map_core::hollow::Spec {
            thickness,
            outward: tool.get_direction() == 1,
            open_faces,
        },
        &stamp,
    )?;
    remember_draft(tool, session);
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
            link.with(|app, _| close_openings(&app.global::<HollowTool>()));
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
                let result = token(tool).and_then(|token| {
                    session.look_inside_hollow(token, tool.get_cavity().saturating_sub(1) as usize)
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
