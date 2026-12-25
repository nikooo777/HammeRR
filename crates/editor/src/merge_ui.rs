use std::rc::Rc;

use slint::{ComponentHandle, Model, VecModel};

use crate::docked_tool::{Link, has_same_selection, selection_stamp};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::{AppWindow, MergeRow, MergeTool};

fn parameters(tool: &MergeTool) -> Result<Vec<u32>, String> {
    let mut sources = tool
        .get_sources()
        .iter()
        .filter(|row| row.selected)
        .map(|row| {
            row.solid
                .parse::<u32>()
                .map_err(|_| "Invalid source brush".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    sources.sort_unstable();
    Ok(sources)
}

fn can_preview(tool: &MergeTool) -> bool {
    parameters(tool)
        .is_ok_and(|sources| (2..=map_core::merge::MAX_BRUSHES).contains(&sources.len()))
}

fn row(source: &editor_core::session::carving::Source, selected: bool) -> MergeRow {
    let size = source.maxs - source.mins;
    let owner = match source.owner {
        map_core::ObjectId::Solid(_) => String::new(),
        map_core::ObjectId::Entity(id) => format!(" · entity {id}"),
    };
    MergeRow {
        solid: source.solid.to_string().into(),
        label: format!(
            "Brush {} · {} × {} × {}{owner}",
            source.solid, size.x, size.y, size.z
        )
        .into(),
        selected,
    }
}

pub fn open(tool: &MergeTool, session: &mut Session) {
    tool.set_source("".into());
    refresh(tool, session);
}

fn refresh(tool: &MergeTool, session: &mut Session) {
    let source = selection_stamp(session);
    let unchanged = tool.get_source() == source;
    if !unchanged {
        if let Ok(token) = tool.get_token().parse::<u64>() {
            let _ = session.cancel_merge(token);
        }
        tool.set_message("".into());
    }
    let report = session.merge_report();
    let preview = &report["preview"];
    let token = preview["token"].as_str().unwrap_or_default();
    let chosen = if !token.is_empty() && tool.get_token() != token {
        tool.set_message("".into());
        preview["result"]["sources"].as_array().map(|ids| {
            ids.iter()
                .map(|id| id.as_u64().unwrap() as u32)
                .collect::<Vec<_>>()
        })
    } else if has_same_selection(&tool.get_source(), &source) {
        parameters(tool).ok()
    } else {
        None
    };
    let sources = if session.can_clip_selection() {
        session.merge_sources().unwrap_or_else(|error| {
            tool.set_message(error.into());
            Vec::new()
        })
    } else {
        Vec::new()
    };
    let rows = sources
        .iter()
        .map(|source| {
            row(
                source,
                chosen
                    .as_ref()
                    .is_none_or(|ids| ids.contains(&source.solid)),
            )
        })
        .collect::<Vec<_>>();
    tool.set_sources(Rc::new(VecModel::from(rows)).into());
    tool.set_source(source.into());
    tool.set_stamp(session.merge_stamp().into());
    tool.set_token(token.into());
    if !unchanged && preview.is_null() && can_preview(tool) {
        tool.set_preview_due(true);
    }
    tool.set_ready(
        !preview.is_null()
            && parameters(tool)
                .is_ok_and(|sources| preview["result"]["sources"] == serde_json::json!(sources)),
    );
    tool.set_summary(if preview.is_null() {
        "".into()
    } else {
        let result = &preview["result"];
        format!(
            "{} brushes → 1 brush with {} faces",
            result["sources"].as_array().unwrap().len(),
            result["faces"].as_array().unwrap().len()
        )
        .into()
    });
}

pub fn refresh_changed(tool: &MergeTool, session: &mut Session) {
    if tool.get_stamp() != session.merge_stamp() || tool.get_source() != selection_stamp(session) {
        refresh(tool, session);
    }
}

fn show_new_sources(tool: &MergeTool, session: &mut Session) {
    refresh(tool, session);
    if tool.get_ready() {
        tool.set_ready(false);
        tool.set_preview_due(true);
    }
}

fn choose_source(tool: &MergeTool, session: &mut Session, solid: &str) {
    let sources = tool.get_sources();
    for (index, mut row) in sources.iter().enumerate() {
        if row.solid == solid {
            row.selected = !row.selected;
            sources.set_row_data(index, row);
        }
    }
    tool.set_ready(false);
    tool.set_message("".into());
    if can_preview(tool) {
        tool.set_preview_due(true);
    } else {
        if let Ok(token) = token(tool) {
            let _ = session.cancel_merge(token);
        }
        refresh(tool, session);
    }
}

fn remember_draft(tool: &MergeTool, session: &Session) {
    tool.set_token(
        session.merge_report()["preview"]["token"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
}

fn preview(tool: &MergeTool, session: &mut Session) -> Result<(), String> {
    let sources = parameters(tool)?;
    let stamp = session.merge_stamp();
    session.preview_merge(&sources, &stamp)?;
    remember_draft(tool, session);
    Ok(())
}

fn token(tool: &MergeTool) -> Result<u64, String> {
    tool.get_token()
        .parse::<u64>()
        .map_err(|_| "Select two or more brushes that touch.".to_string())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<MergeTool>();
    tool.on_choose_source({
        let link = link.clone();
        move |solid| {
            link.with(|app, session| {
                let tool = &app.global::<MergeTool>();
                choose_source(tool, session, &solid);
            });
        }
    });
    tool.on_preview_edit({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<MergeTool>();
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
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = &app.global::<MergeTool>();
                if !tool.get_ready() {
                    return false;
                }
                match token(tool).and_then(|token| session.commit_merge(Actor::User, token)) {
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
                let tool = &app.global::<MergeTool>();
                if let Ok(token) = token(tool) {
                    let _ = session.cancel_merge(token);
                }
            });
            link.finish();
        }
    });
}
