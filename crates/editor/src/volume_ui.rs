use glam::DVec3;
use map_core::region::Match;
use slint::ComponentHandle;

use crate::count::count;
use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::volume::Spec;
use crate::session::{Actor, SelectMode, Session};
use crate::{AppWindow, VolumeTool};

fn corner(value: f64) -> slint::SharedString {
    format!("{}", (value * 1000.0).round() / 1000.0 + 0.0).into()
}

fn load_bounds(tool: &VolumeTool, session: &Session) {
    let [mins, maxs] = session.volume_selection_bounds();
    tool.set_min_x(corner(mins.x));
    tool.set_min_y(corner(mins.y));
    tool.set_min_z(corner(mins.z));
    tool.set_max_x(corner(maxs.x));
    tool.set_max_y(corner(maxs.y));
    tool.set_max_z(corner(maxs.z));
}

fn spec(tool: &VolumeTool) -> Result<Spec, String> {
    let number = |value: slint::SharedString| {
        value
            .trim()
            .parse::<f64>()
            .map_err(|_| "Enter numbers only.".to_owned())
    };
    Ok(Spec {
        mins: DVec3::new(
            number(tool.get_min_x())?,
            number(tool.get_min_y())?,
            number(tool.get_min_z())?,
        ),
        maxs: DVec3::new(
            number(tool.get_max_x())?,
            number(tool.get_max_y())?,
            number(tool.get_max_z())?,
        ),
        faces: tool.get_target() == 1,
        rule: if tool.get_rule() == 1 {
            Match::Contained
        } else {
            Match::Intersecting
        },
        mode: match tool.get_mode() {
            1 => SelectMode::Add,
            2 => SelectMode::Remove,
            3 => SelectMode::Toggle,
            _ => SelectMode::Replace,
        },
    })
}

fn preview(tool: &VolumeTool, session: &mut Session) {
    let result = spec(tool).and_then(|spec| session.preview_volume_selection(spec));
    if result.is_err() {
        session.clear_volume_selection();
    }
    refresh(tool, session);
    tool.set_message(result.err().unwrap_or_default().into());
}

pub fn refresh(tool: &VolumeTool, session: &Session) {
    tool.set_bounds_label(
        if session.selection_bounds().is_some() {
            "Around the selection"
        } else {
            "Around the map"
        }
        .into(),
    );
    let preview = session.volume_preview();
    tool.set_ready(preview.is_some());
    tool.set_summary(
        preview
            .map(|preview| {
                if preview.spec.faces {
                    count(preview.matches.faces.len(), "face", "faces")
                } else {
                    count(preview.matches.objects.len(), "object", "objects")
                }
            })
            .unwrap_or_default()
            .into(),
    );
}

pub fn open(app: &AppWindow, session: &mut Session) {
    let tool = app.global::<VolumeTool>();
    if session.volume_preview().is_none() {
        load_bounds(&tool, session);
        tool.set_target(i32::from(session.face_mode()));
        tool.set_rule(0);
        tool.set_mode(0);
        preview(&tool, session);
        return;
    }
    tool.set_message("".into());
    refresh(&tool, session);
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<VolumeTool>();
    tool.on_preview({
        let link = link.clone();
        move || {
            link.with(|app, session| preview(&app.global::<VolumeTool>(), session));
        }
    });
    tool.on_use_bounds({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<VolumeTool>();
                load_bounds(&tool, session);
                preview(&tool, session);
            });
        }
    });
    tool.on_show_in_view({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let aspect =
                    (app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01);
                let Some(token) = session.volume_preview().map(|preview| preview.token) else {
                    return;
                };
                if let Err(error) = session.frame_volume_selection(token, aspect) {
                    app.global::<VolumeTool>().set_message(error.into());
                }
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<VolumeTool>();
                if tool.get_preview_due() {
                    tool.set_preview_due(false);
                    preview(&tool, session);
                }
                let Some(token) = session.volume_preview().map(|preview| preview.token) else {
                    return false;
                };
                match session.commit_volume_selection(Actor::User, token) {
                    Ok(_) => true,
                    Err(error) => {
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
    tool.on_cancel(move || {
        link.with(|_, session| session.clear_volume_selection());
        link.finish();
    });
}
