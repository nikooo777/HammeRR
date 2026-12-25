use glam::DVec3;
use map_core::region::Match;
use slint::ComponentHandle;

use crate::count::count;
use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::volume::Spec;
use crate::session::{Actor, SelectMode, Session};
use crate::{AppWindow, VolumeTool};

fn show_corners(tool: &VolumeTool, [mins, maxs]: [DVec3; 2]) {
    let text = |value: f64| slint::SharedString::from((value + 0.0).to_string());
    tool.set_min_x(text(mins.x));
    tool.set_min_y(text(mins.y));
    tool.set_min_z(text(mins.z));
    tool.set_max_x(text(maxs.x));
    tool.set_max_y(text(maxs.y));
    tool.set_max_z(text(maxs.z));
}

fn suggest_corners(tool: &VolumeTool, corners: [DVec3; 2]) {
    show_corners(
        tool,
        corners.map(|corner| (corner * 1000.0).round() / 1000.0),
    );
}

fn load(tool: &VolumeTool, spec: &Spec) {
    show_corners(tool, [spec.mins, spec.maxs]);
    tool.set_target(i32::from(spec.faces));
    tool.set_rule(i32::from(spec.rule == Match::Contained));
    tool.set_mode(match spec.mode {
        SelectMode::Replace => 0,
        SelectMode::Add => 1,
        SelectMode::Remove => 2,
        SelectMode::Toggle => 3,
    });
}

fn token(session: &Session) -> slint::SharedString {
    session
        .volume_preview()
        .map(|preview| preview.token.to_string())
        .unwrap_or_default()
        .into()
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

fn count_again(tool: &VolumeTool, session: &mut Session) {
    let result = spec(tool).and_then(|spec| session.preview_volume_selection(spec));
    if result.is_err() && tool.get_token() == token(session) {
        session.clear_volume_selection();
    }
    present(tool, session);
    tool.set_message(result.err().unwrap_or_default().into());
}

fn ask_again(tool: &VolumeTool, session: &Session) {
    if session.volume_preview().is_some() {
        tool.set_held(tool.get_held() + 1);
        tool.set_message(
            format!(
                "The map changed: {} now. Click Select again.",
                tool.get_summary()
            )
            .into(),
        );
    }
}

fn preview(tool: &VolumeTool, session: &mut Session) {
    let outdated = tool.get_token() != token(session) || session.volume_preview_is_outdated();
    count_again(tool, session);
    if outdated {
        ask_again(tool, session);
    }
}

pub fn refresh(tool: &VolumeTool, session: &mut Session, may_renew: bool) {
    if tool.get_preview_due() {
        return;
    }
    if tool.get_token() != token(session) {
        let message = match session.volume_preview() {
            Some(preview) => {
                load(tool, &preview.spec);
                ""
            }
            None => "Another action removed the preview. Change a value to see it again.",
        };
        tool.set_held(tool.get_held() + 1);
        tool.set_message(message.into());
    } else if session.volume_preview_is_outdated() {
        if !may_renew {
            return;
        }
        let summary = tool.get_summary();
        count_again(tool, session);
        if tool.get_summary() != summary {
            ask_again(tool, session);
        }
        return;
    }
    present(tool, session);
}

fn present(tool: &VolumeTool, session: &Session) {
    tool.set_token(token(session));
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
    tool.set_preview_due(false);
    tool.set_held(0);
    if let Some(shown) = session.volume_preview() {
        load(&tool, &shown.spec);
        tool.set_message("".into());
        present(&tool, session);
        return;
    }
    suggest_corners(&tool, session.volume_selection_bounds());
    tool.set_target(i32::from(session.face_mode()));
    tool.set_rule(0);
    tool.set_mode(0);
    tool.set_message("".into());
    present(&tool, session);
    tool.set_preview_due(true);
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
                suggest_corners(&tool, session.volume_selection_bounds());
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
                if tool.get_token() != token(session) {
                    refresh(&tool, session, true);
                    tool.set_message(
                        "The preview changed. Check the values, then click Select again.".into(),
                    );
                    return false;
                }
                let Some(token) = session
                    .volume_preview()
                    .filter(|_| tool.get_held() == 0)
                    .map(|preview| preview.token)
                else {
                    return false;
                };
                if session.commit_volume_selection(Actor::User, token).is_ok() {
                    return true;
                }
                count_again(&tool, session);
                ask_again(&tool, session);
                false
            });
            if applied == Some(true) {
                link.finish();
            }
        }
    });
    tool.on_cancel(move || {
        link.with(|app, session| {
            if app.global::<VolumeTool>().get_token() == token(session) {
                session.clear_volume_selection();
            }
        });
        link.finish();
    });
}
