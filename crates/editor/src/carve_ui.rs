use std::rc::Rc;

use map_core::clip::{TerrainBlendMode, TerrainMode};
use slint::{ComponentHandle, Model, VecModel};

use crate::docked_tool::{Link, has_same_selection, selection_stamp};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::{AppWindow, CarveRow, CarveTool};

fn terrain_options(tool: &CarveTool) -> Result<(TerrainMode, TerrainBlendMode, bool), String> {
    let terrain_mode = match tool.get_terrain_mode() {
        0 => TerrainMode::Grid,
        1 => TerrainMode::Flat,
        2 => TerrainMode::Cells,
        3 => TerrainMode::Fragments,
        _ => return Err("Choose a terrain cut mode".into()),
    };
    let blend_mode = match tool.get_blend_mode() {
        0 => TerrainBlendMode::Exact,
        1 => TerrainBlendMode::NativeFloat,
        2 => TerrainBlendMode::NearestByte,
        _ => return Err("Choose a blend sampling policy".into()),
    };
    if blend_mode != TerrainBlendMode::Exact && terrain_mode != TerrainMode::Fragments {
        return Err("Native float and Nearest byte require Retile surface triangles".into());
    }
    let partition_neighbors = tool.get_partition_neighbors();
    if partition_neighbors && !terrain_mode.allows_neighbor_partition() {
        return Err("Split neighboring terrain is unavailable for Retile flat terrain".into());
    }
    Ok((terrain_mode, blend_mode, partition_neighbors))
}

fn terrain_options_changed(tool: &CarveTool) {
    queue_preview(tool);
}

fn cut_material(tool: &CarveTool) -> Result<map_core::carve::CutMaterialPolicy, String> {
    match tool.get_cut_material_policy() {
        0 => Ok(map_core::carve::CutMaterialPolicy::Cutter),
        1 => Ok(map_core::carve::CutMaterialPolicy::Target),
        2 => {
            let material = tool.get_cut_material().trim().to_ascii_uppercase();
            if material.is_empty() {
                return Err("Choose a material for new cut faces".into());
            }
            source_formats::keyvalues::validate_string(&material)
                .map_err(|error| error.to_string())?;
            Ok(map_core::carve::CutMaterialPolicy::Material(material))
        }
        _ => Err("Choose the surface settings for new cut faces".into()),
    }
}

fn queue_preview(tool: &CarveTool) {
    tool.set_ready(false);
    tool.set_message("".into());
    if can_preview(tool) {
        tool.set_preview_due(true);
    }
}

fn material_changed(tool: &CarveTool) {
    queue_preview(tool);
}

pub fn material_target(tool: &CarveTool, session: &Session) -> String {
    format!(
        "{}:{:?}:{}:{}:{:?}",
        session.carve_stamp(),
        parameters(tool),
        tool.get_cut_material_policy(),
        tool.get_cut_material(),
        terrain_options(tool),
    )
}

pub fn choose_material(
    tool: &CarveTool,
    session: &Session,
    target: &str,
    material: &str,
) -> Result<(), String> {
    if material_target(tool, session) != target {
        return Err("Carve fields, map or preview changed. Open the material picker again.".into());
    }
    tool.set_cut_material(material.into());
    tool.set_cut_material_policy(2);
    material_changed(tool);
    Ok(())
}

fn parameters(tool: &CarveTool) -> Result<(Vec<u32>, Vec<u32>), String> {
    let rows = tool.get_targets();
    let mut cutters = rows
        .iter()
        .filter(|row| row.cutter)
        .map(|row| {
            row.solid
                .parse::<u32>()
                .map_err(|_| "Invalid cutter brush".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut targets = rows
        .iter()
        .filter(|row| row.selected && !row.cutter)
        .map(|row| {
            row.solid
                .parse::<u32>()
                .map_err(|_| "Invalid target brush".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    cutters.sort_unstable();
    targets.sort_unstable();
    if rows.iter().any(|row| {
        row.terrain
            && row
                .solid
                .parse::<u32>()
                .is_ok_and(|id| cutters.contains(&id))
    }) {
        return Err("Terrain brushes can only be targets".into());
    }
    Ok((cutters, targets))
}

fn can_preview(tool: &CarveTool) -> bool {
    cut_material(tool).is_ok()
        && terrain_options(tool).is_ok()
        && parameters(tool).is_ok_and(|(cutters, targets)| {
            !cutters.is_empty()
                && cutters.len() <= map_core::carve::MAX_CUTTERS
                && !targets.is_empty()
                && targets.len() <= map_core::carve::MAX_TARGETS
        })
}

pub fn open(tool: &CarveTool, session: &mut Session) {
    tool.set_source("".into());
    refresh(tool, session);
}

fn refresh(tool: &CarveTool, session: &mut Session) {
    let source = selection_stamp(session);
    let unchanged_source = tool.get_source() == source;
    let same_selection = has_same_selection(&tool.get_source(), &source);
    if !unchanged_source {
        if let Ok(token) = tool.get_token().parse::<u64>() {
            let _ = session.cancel_carve(token);
        }
        tool.set_message("".into());
    }
    let report = session.carve_state();
    let preview = &report["preview"];
    let token = preview["token"].as_str().unwrap_or_default();
    let previous = parameters(tool).ok();
    match session.carve_sources() {
        Ok(sources) => {
            tool.set_has_terrain(sources.iter().any(|source| source.terrain));
            let incoming = !token.is_empty() && tool.get_token() != token;
            if !incoming && !same_selection {
                tool.set_terrain_mode(0);
                tool.set_blend_mode(0);
                tool.set_partition_neighbors(false);
            }
            if incoming {
                tool.set_message("".into());
                let policy = &preview["result"]["cut_material"];
                tool.set_cut_material_policy(match policy["policy"].as_str() {
                    Some("target") => 1,
                    Some("material") => 2,
                    _ => 0,
                });
                if let Some(material) = policy["material"].as_str() {
                    tool.set_cut_material(material.into());
                }
                tool.set_terrain_mode(match preview["result"]["terrain_mode"].as_str() {
                    Some("flat") => 1,
                    Some("cells") => 2,
                    Some("fragments") => 3,
                    _ => 0,
                });
                tool.set_blend_mode(match preview["result"]["blend_mode"].as_str() {
                    Some("native_float") => 1,
                    Some("nearest_byte") => 2,
                    _ => 0,
                });
                tool.set_partition_neighbors(
                    preview["result"]["partition_neighbors"]
                        .as_bool()
                        .unwrap_or_default(),
                );
            }
            let cutters = if incoming {
                preview["result"]["cutters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| id.as_u64().unwrap() as u32)
                    .collect::<Vec<_>>()
            } else if same_selection {
                previous
                    .as_ref()
                    .map_or_else(Vec::new, |(cutters, _)| cutters.clone())
            } else {
                sources
                    .iter()
                    .rfind(|source| !source.terrain)
                    .map(|source| vec![source.solid])
                    .unwrap_or_default()
            };
            let targets = if incoming {
                preview["targets"].as_array().map(|ids| {
                    ids.iter()
                        .map(|id| id.as_u64().unwrap() as u32)
                        .collect::<Vec<_>>()
                })
            } else if same_selection {
                previous.map(|(_, targets)| targets)
            } else {
                None
            };
            let rows = sources
                .iter()
                .map(|source| {
                    let size = source.maxs - source.mins;
                    CarveRow {
                        solid: source.solid.to_string().into(),
                        label: format!(
                            "{} {}",
                            if source.terrain { "Terrain" } else { "Brush" },
                            source.solid
                        )
                        .into(),
                        detail: if source.terrain_faces > 1 {
                            "Only one terrain face can be cut".into()
                        } else {
                            format!("{} × {} × {}", size.x, size.y, size.z).into()
                        },
                        selected: !cutters.contains(&source.solid)
                            && targets
                                .as_ref()
                                .is_none_or(|targets| targets.contains(&source.solid)),
                        cutter: cutters.contains(&source.solid),
                        terrain: source.terrain,
                    }
                })
                .collect::<Vec<_>>();
            tool.set_targets(Rc::new(VecModel::from(rows)).into());
        }
        Err(error) => {
            tool.set_has_terrain(false);
            tool.set_targets(Rc::new(VecModel::from(Vec::<CarveRow>::new())).into());
            tool.set_message(error.into());
        }
    }
    tool.set_stamp(session.carve_stamp().into());
    tool.set_source(source.into());
    tool.set_token(token.into());
    if !unchanged_source && preview.is_null() && can_preview(tool) {
        tool.set_preview_due(true);
    }
    tool.set_ready(
        !preview.is_null()
            && !report["handle"].is_null()
            && parameters(tool).is_ok_and(|(cutters, targets)| {
                preview["result"]["cutters"] == serde_json::json!(cutters)
                    && preview["targets"] == serde_json::json!(targets)
                    && cut_material(tool).is_ok_and(|policy| {
                        preview["result"]["cut_material"]
                            == editor_core::session::carving::cut_material_json(&policy)
                    })
                    && terrain_options(tool).is_ok_and(|(terrain, blend, partition)| {
                        let terrain = match terrain {
                            TerrainMode::Grid => "grid",
                            TerrainMode::Flat => "flat",
                            TerrainMode::Cells => "cells",
                            TerrainMode::Fragments => "fragments",
                        };
                        let blend = match blend {
                            TerrainBlendMode::Exact => "exact",
                            TerrainBlendMode::NativeFloat => "native_float",
                            TerrainBlendMode::NearestByte => "nearest_byte",
                        };
                        preview["result"]["terrain_mode"] == terrain
                            && preview["result"]["blend_mode"] == blend
                            && preview["result"]["partition_neighbors"] == partition
                    })
            }),
    );
    tool.set_summary(if preview.is_null() {
        "".into()
    } else {
        let changes = preview["result"]["changes"].as_array().unwrap();
        let fragments: usize = changes
            .iter()
            .map(|change| change["fragments"].as_array().unwrap().len())
            .sum();
        let removed = preview["result"]["removed"].as_array().unwrap().len();
        let untouched = preview["result"]["unchanged"].as_array().unwrap().len();
        let targets = changes.len() + untouched;
        let terrain = &preview["result"]["terrain_work"];
        let patches = terrain["patches"].as_u64().unwrap_or_default();
        let terrain_summary = if terrain["sources"].as_u64().unwrap_or_default() == 0 {
            String::new()
        } else {
            format!(
                "\n{patches} terrain patches · {} samples · {} triangles",
                terrain["vertices"], terrain["triangles"]
            )
        };
        let mut lines = vec![format!(
            "{} → {}",
            crate::count::count(targets, "brush", "brushes"),
            crate::count::count(fragments, "piece", "pieces")
        )];
        if removed > 0 {
            lines.push(format!("{removed} removed completely"));
        }
        if untouched > 0 {
            lines.push(format!("{untouched} not touched by the cutters"));
        }
        format!("{}{terrain_summary}", lines.join("\n")).into()
    });
    if let Some(error) = preview["guard_error"].as_str() {
        tool.set_message(error.into());
    }
}

pub fn refresh_changed(tool: &CarveTool, session: &mut Session) {
    if tool.get_stamp() != session.carve_stamp() || tool.get_source() != selection_stamp(session) {
        refresh(tool, session);
    }
}

fn show_new_sources(tool: &CarveTool, session: &mut Session) {
    refresh(tool, session);
    if tool.get_ready() {
        tool.set_ready(false);
        tool.set_preview_due(true);
    }
}

fn choose_role(tool: &CarveTool, session: &mut Session, solid: &str, role: i32) {
    let rows = tool.get_targets();
    for (index, mut row) in rows.iter().enumerate() {
        if row.solid == solid {
            if role == 0 && row.terrain {
                tool.set_message("Terrain can be cut, but it cannot cut other brushes.".into());
                return;
            }
            row.cutter = role == 0;
            row.selected = role == 1;
            rows.set_row_data(index, row);
        }
    }
    queue_preview(tool);
    if !tool.get_preview_due() {
        if let Ok(token) = token(tool) {
            let _ = session.cancel_carve(token);
        }
        refresh(tool, session);
        tool.set_message("Choose at least one cutter and one brush to cut.".into());
    }
}

fn token(tool: &CarveTool) -> Result<u64, String> {
    tool.get_token()
        .parse::<u64>()
        .map_err(|_| "Choose a cutter and the brushes to cut.".to_string())
}

fn remember_draft(tool: &CarveTool, session: &Session) {
    tool.set_token(
        session.carve_state()["preview"]["token"]
            .as_str()
            .unwrap_or_default()
            .into(),
    );
}

fn preview(tool: &CarveTool, session: &mut Session) -> Result<(), String> {
    let (cutters, targets) = parameters(tool)?;
    let policy = cut_material(tool)?;
    let (terrain_mode, blend_mode, partition_neighbors) = terrain_options(tool)?;
    let stamp = session.carve_stamp();
    session.preview_carve_request(editor_core::session::carving::CarveRequest {
        cutters: &cutters,
        targets: &targets,
        cut_material: &policy,
        terrain_mode,
        blend_mode,
        partition_neighbors,
        stamp: &stamp,
    })?;
    remember_draft(tool, session);
    Ok(())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<CarveTool>();
    tool.on_terrain_mode_changed({
        let link = link.clone();
        move || {
            link.with(|app, _| {
                let tool = &app.global::<CarveTool>();
                tool.set_blend_mode(0);
                tool.set_partition_neighbors(false);
                terrain_options_changed(tool);
            });
        }
    });
    tool.on_terrain_options_changed({
        let link = link.clone();
        move || {
            link.with(|app, _| terrain_options_changed(&app.global::<CarveTool>()));
        }
    });
    tool.on_cut_material_changed({
        let link = link.clone();
        move || {
            link.with(|app, _| material_changed(&app.global::<CarveTool>()));
        }
    });
    tool.on_choose_role({
        let link = link.clone();
        move |solid, role| {
            link.with(|app, session| {
                let tool = &app.global::<CarveTool>();
                choose_role(tool, session, &solid, role);
            });
        }
    });
    tool.on_preview_edit({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = &app.global::<CarveTool>();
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
                let tool = &app.global::<CarveTool>();
                if !tool.get_ready() {
                    return false;
                }
                match token(tool).and_then(|token| session.commit_carve(Actor::User, token)) {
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
                let tool = &app.global::<CarveTool>();
                if let Ok(token) = token(tool) {
                    let _ = session.cancel_carve(token);
                }
            });
            link.finish();
        }
    });
}
