use serde_json::Value;
use slint::ComponentHandle;

use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::ropes::Command;
use crate::session::{
    Actor, Pointer, Session,
    rope_placement::{Endpoint, Request},
};
use crate::{AppWindow, RopeTool, ui::preview_image};

const AGENT_WORKS: &str = "Take over the rope of the agent, or wait until it is closed.";

fn request(tool: &RopeTool) -> Result<Request, String> {
    let material = tool.get_material().trim().to_owned();
    if material.is_empty() {
        return Err("Choose a rope material first.".into());
    }
    Ok(Request {
        material,
        slack: tool.get_slack(),
        width: tool
            .get_rope_width()
            .trim()
            .parse()
            .map_err(|_| "Enter the width as a number.")?,
    })
}

fn place_label(end: &Value) -> String {
    end["point"]
        .as_array()
        .map(|point| {
            point
                .iter()
                .filter_map(Value::as_f64)
                .map(|value| format!("{}", (value * 10.0).round() / 10.0 + 0.0))
                .collect::<Vec<_>>()
                .join("  ")
        })
        .unwrap_or_default()
}

fn show_material(tool: &RopeTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn present(tool: &RopeTool, session: &Session) {
    let mut report = session.get_rope_placement();
    let foreign = is_foreign(&report["draft"]);
    tool.set_agent_preview(foreign);
    if foreign {
        report["draft"].take();
    } else if tool.get_message() == AGENT_WORKS {
        tool.set_message("".into());
    }
    let draft = &report["draft"];
    tool.set_start(place_label(&draft["start"]).into());
    tool.set_end(place_label(&draft["end"]).into());
    tool.set_ready(
        draft["owner"] == Actor::User.label()
            && draft["valid"] == true
            && draft["ready"] == true
            && draft["picking_endpoint"].is_null()
            && has_settings_of_panel(tool, draft),
    );
}

fn has_settings_of_panel(tool: &RopeTool, draft: &Value) -> bool {
    request(tool).is_ok_and(|request| {
        draft["material"] == request.material
            && draft["slack"] == request.slack
            && draft["width"] == request.width
    })
}

fn load(tool: &RopeTool, draft: &Value) {
    if let Some(material) = draft["material"].as_str() {
        tool.set_material(material.into());
    }
    if let Some(slack) = draft["slack"].as_i64() {
        tool.set_slack(slack as i32);
    }
    if let Some(width) = draft["width"].as_f64() {
        tool.set_rope_width(width.to_string().into());
    }
}

/// An agent works on a rope that it could still place.
fn is_foreign(draft: &Value) -> bool {
    draft["owner"].is_string()
        && draft["owner"] != Actor::User.label()
        && (draft["valid"] == true || !draft["picking_endpoint"].is_null())
}

fn own_token(session: &Session) -> Option<u64> {
    let report = session.get_rope_placement();
    let draft = &report["draft"];
    draft["token"]
        .as_u64()
        .filter(|_| draft["owner"] == Actor::User.label())
}

/// The ends that are already set stay when only a setting is wrong.
fn current_token(tool: &RopeTool, session: &mut Session) -> Result<u64, String> {
    let request = request(tool)?;
    let report = session.get_rope_placement();
    let draft = &report["draft"];
    if is_foreign(draft) {
        return Err(AGENT_WORKS.into());
    }
    if let Some(token) = draft["token"].as_u64() {
        if draft["valid"] == true {
            return draft_token(&session.update_rope_placement(Actor::User, token, request)?);
        }
        let report = session.review_rope_placement(Actor::User, token)?;
        session.cancel_rope_placement(Actor::User, draft_token(&report)?)?;
    }
    let snapshot = session.rope_placement_stamp();
    draft_token(&session.begin_rope_placement(Actor::User, request, &snapshot)?)
}

fn draft_token(report: &Value) -> Result<u64, String> {
    report["draft"]["token"]
        .as_u64()
        .ok_or_else(|| "The rope could not be prepared.".into())
}

fn cancel(session: &mut Session) {
    if let Some(token) = own_token(session) {
        let _ = session.cancel_rope_placement(Actor::User, token);
    }
}

fn next_end(draft: &Value) -> i32 {
    match draft["picking_endpoint"].as_str() {
        Some("start") => 0,
        Some(_) => 1,
        None => i32::from(!draft["start"].is_null()),
    }
}

fn take_over(tool: &RopeTool, session: &mut Session) -> Result<(), String> {
    let mut report = session.get_rope_placement();
    let draft = report["draft"].take();
    let token = draft["token"]
        .as_u64()
        .ok_or("The agent has closed its rope.")?;
    session.review_rope_placement(Actor::User, token)?;
    load(tool, &draft);
    tool.set_next_end(next_end(&draft));
    tool.set_preview_due(false);
    tool.set_message("".into());
    show_material(tool, session);
    present(tool, session);
    Ok(())
}

pub fn open(app: &AppWindow, session: &mut Session) {
    let tool = app.global::<RopeTool>();
    tool.set_message("".into());
    tool.set_summary("".into());
    if own_token(session).is_some() {
        let draft = session.get_rope_placement()["draft"].take();
        load(&tool, &draft);
        tool.set_next_end(next_end(&draft));
    } else {
        tool.set_next_end(0);
    }
    show_material(&tool, session);
    present(&tool, session);
}

pub fn refresh(tool: &RopeTool, session: &Session) {
    present(tool, session);
    if tool.get_start().is_empty() && tool.get_end().is_empty() {
        tool.set_next_end(0);
    }
}

pub fn choose_material(tool: &RopeTool, session: &Session, material: &str) {
    tool.set_material(material.into());
    show_material(tool, session);
    tool.set_preview_due(true);
}

pub fn place(
    tool: &RopeTool,
    session: &mut Session,
    camera: render::Camera,
    pointer: Pointer,
) -> Result<(), String> {
    if camera.projection.axes().is_some() {
        return Err("Ropes hang from surfaces. Click in the 3D view.".into());
    }
    tool.set_message("".into());
    tool.set_summary("".into());
    let token = current_token(tool, session)?;
    let endpoint = match tool.get_next_end() {
        0 => Endpoint::Start,
        _ => Endpoint::End,
    };
    let stamp = session.rope_placement_pick_stamp();
    let picking = session.begin_rope_placement_pick(
        Actor::User,
        token,
        endpoint,
        camera,
        pointer.size,
        &stamp,
    )?;
    let token = draft_token(&picking)?;
    let picked = session.pick_rope_placement_pixel(Actor::User, token, pointer);
    if picked.is_err() {
        let _ = session.cancel_rope_placement_pick(Actor::User, token);
    } else {
        tool.set_next_end(1);
    }
    present(tool, session);
    picked.map(|_| ())
}

fn apply(session: &mut Session) -> Result<(), String> {
    let token = own_token(session).ok_or("Click the start and the end of the rope first.")?;
    session.apply_rope_placement(Actor::User, token)?;
    Ok(())
}

fn show_placed_ropes(link: &Link) -> Result<(), String> {
    let Some(access) = link.access() else {
        return Ok(());
    };
    let snapshot = access.with_session(|session| {
        let mut view = session.view();
        if !view.rope_preview {
            view.rope_preview = true;
            session.set_view(view)?;
        }
        Ok(session.rope_preview_clock().snapshot)
    })?;
    access
        .rope_preview(Actor::User, &snapshot, Command::Prepare, true)
        .map(|_| ())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<RopeTool>();
    tool.on_material_changed({
        let link = link.clone();
        move || {
            link.with(|app, session| show_material(&app.global::<RopeTool>(), session));
        }
    });
    tool.on_preview({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<RopeTool>();
                let result = if own_token(session).is_some() {
                    current_token(&tool, session).map(|_| ())
                } else {
                    request(&tool).map(|_| ())
                };
                present(&tool, session);
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_take_over({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<RopeTool>();
                if let Err(error) = take_over(&tool, session) {
                    tool.set_message(error.into());
                }
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<RopeTool>();
                let result = apply(session);
                present(&tool, session);
                match result {
                    Ok(()) => {
                        tool.set_next_end(0);
                        tool.set_message("".into());
                        tool.set_summary(
                            "Rope added. Click a surface to start the next one.".into(),
                        );
                        true
                    }
                    Err(error) => {
                        tool.set_message(error.into());
                        false
                    }
                }
            });
            if applied == Some(true)
                && let Err(error) = show_placed_ropes(&link)
            {
                link.report(&error);
            }
        }
    });
    tool.on_cancel(move || {
        link.with(|_, session| cancel(session));
        link.finish();
    });
}
