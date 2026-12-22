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
    let report = session.get_rope_placement();
    let draft = &report["draft"];
    tool.set_start(place_label(&draft["start"]).into());
    tool.set_end(place_label(&draft["end"]).into());
    tool.set_ready(
        draft["owner"] == Actor::User.label()
            && draft["valid"] == true
            && draft["ready"] == true
            && draft["picking_endpoint"].is_null(),
    );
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

fn owned_token(session: &mut Session) -> Option<u64> {
    let report = session.get_rope_placement();
    let draft = &report["draft"];
    let token = draft["token"].as_u64()?;
    if draft["owner"] == Actor::User.label() {
        return Some(token);
    }
    session.review_rope_placement(Actor::User, token).ok()?["draft"]["token"].as_u64()
}

fn current_token(tool: &RopeTool, session: &mut Session) -> Result<u64, String> {
    let request = request(tool)?;
    if let Some(token) = owned_token(session) {
        if let Ok(report) = session.update_rope_placement(Actor::User, token, request.clone()) {
            return draft_token(&report);
        }
        session.cancel_rope_placement(Actor::User, token)?;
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
    if let Some(token) = owned_token(session) {
        let _ = session.cancel_rope_placement(Actor::User, token);
    }
}

pub fn open(app: &AppWindow, session: &mut Session) {
    let tool = app.global::<RopeTool>();
    tool.set_message("".into());
    tool.set_summary("".into());
    let _ = owned_token(session);
    let draft = session.get_rope_placement()["draft"].take();
    load(&tool, &draft);
    tool.set_next_end(i32::from(!draft["start"].is_null()));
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

fn apply(tool: &RopeTool, session: &mut Session) -> Result<(), String> {
    let token = current_token(tool, session)?;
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
                let started = !session.get_rope_placement()["draft"].is_null();
                let result = if started {
                    current_token(&tool, session).map(|_| ())
                } else {
                    request(&tool).map(|_| ())
                };
                present(&tool, session);
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<RopeTool>();
                let result = apply(&tool, session);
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
