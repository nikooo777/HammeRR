use glam::{DVec2, DVec3};
use map_core::transfer::Options;
use serde_json::Value;
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::{Link, PREVIEW_REMOVED, resting_point};
use crate::runtime::DocumentAccess;
use crate::session::clipboard::narrowed_links_note;
use crate::session::{Actor, PASTE, Pointer, Session};
use crate::ui::due_preview::pause;
use crate::{AppWindow, PasteTool};

const STEPS_PER_UNIT: f64 = 1000.0;

type Setter = fn(&PasteTool, SharedString);

const OFFSET: [Setter; 3] = [
    |tool, value| tool.set_offset_x(value),
    |tool, value| tool.set_offset_y(value),
    |tool, value| tool.set_offset_z(value),
];
const ROTATION: [Setter; 3] = [
    |tool, value| tool.set_rotation_x(value),
    |tool, value| tool.set_rotation_y(value),
    |tool, value| tool.set_rotation_z(value),
];
const SCALE: [Setter; 3] = [
    |tool, value| tool.set_scale_x(value),
    |tool, value| tool.set_scale_y(value),
    |tool, value| tool.set_scale_z(value),
];
const PIVOT: [Setter; 3] = [
    |tool, value| tool.set_pivot_x(value),
    |tool, value| tool.set_pivot_y(value),
    |tool, value| tool.set_pivot_z(value),
];

fn vector(values: [SharedString; 3]) -> Result<DVec3, String> {
    let mut result = DVec3::ZERO;
    for (axis, value) in values.into_iter().enumerate() {
        result[axis] = value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or("Enter numbers only.")?;
    }
    Ok(result)
}

fn set_vector(tool: &PasteTool, setters: [Setter; 3], value: DVec3) {
    for (axis, set) in setters.into_iter().enumerate() {
        set(tool, format_number(value[axis]).into());
    }
}

const NEW_NAMES: &str = "The map changed after the cut, so the objects get new names. Check the preview, then click Paste.";

const INSTANCE_CHANGED: &str =
    "An instance changed, so links or names may be different. Check the preview, then click Paste.";

pub fn removal_message(session: &Session) -> &'static str {
    if session.lost_prefab_preview() {
        "This placement ended. Use Prefabs… → Place in map again or Edit → Paste special… for the clipboard."
    } else {
        PREVIEW_REMOVED
    }
}

fn restores_names(tool: &PasteTool, session: &Session) -> bool {
    session.can_restore_cut_names() && tool.get_restore_names()
}

fn loses_old_names(tool: &PasteTool, session: &Session) -> bool {
    tool.get_promised_old_names() && !restores_names(tool, session)
}

fn options(tool: &PasteTool, session: &Session) -> Result<Options, String> {
    let scale = vector([tool.get_scale_x(), tool.get_scale_y(), tool.get_scale_z()])?;
    if scale.min_element() <= 0.0 {
        return Err("The scale must be greater than zero.".into());
    }
    Ok(Options {
        offset: offset(tool)?,
        rotation: vector([
            tool.get_rotation_x(),
            tool.get_rotation_y(),
            tool.get_rotation_z(),
        ])?,
        scale,
        pivot: tool
            .get_custom_pivot()
            .then(|| vector([tool.get_pivot_x(), tool.get_pivot_y(), tool.get_pivot_z()]))
            .transpose()?,
        texture_lock: tool.get_texture_lock(),
        keep_external: tool.get_keep_links(),
        restore_names: restores_names(tool, session),
    })
}

fn offset(tool: &PasteTool) -> Result<DVec3, String> {
    vector([
        tool.get_offset_x(),
        tool.get_offset_y(),
        tool.get_offset_z(),
    ])
}

fn load(tool: &PasteTool, options: &Options) {
    set_vector(tool, OFFSET, options.offset);
    set_vector(tool, ROTATION, options.rotation);
    set_vector(tool, SCALE, options.scale);
    set_vector(tool, PIVOT, options.pivot.unwrap_or_default());
    tool.set_custom_pivot(options.pivot.is_some());
    tool.set_texture_lock(options.texture_lock);
    tool.set_keep_links(options.keep_external);
    tool.set_restore_names(options.restore_names);
    tool.set_refused(false);
}

fn token(session: &Session) -> SharedString {
    session
        .paste_token()
        .map(|token| token.to_string())
        .unwrap_or_default()
        .into()
}

fn instances(session: &Session) -> SharedString {
    session.outside_changes().instances.to_string().into()
}

fn contents(session: &Session) -> SharedString {
    session.clipboard_contents().to_string().into()
}

fn present(tool: &PasteTool, session: &Session) {
    let _look = session.one_look();
    let report = session.clipboard_report();
    let payload = &report["payload"];
    let preview = &report["preview"];
    let prefab = preview["prefab_source"].as_str();
    tool.set_title(
        prefab
            .map_or("Paste special".to_owned(), |name| {
                format!("Place {}", name.trim_end_matches(".vmf"))
            })
            .into(),
    );
    tool.set_can_restore(report["can_restore_cut_names"] == true);
    tool.set_token(token(session));
    tool.set_stamp(session.clipboard_stamp().into());
    tool.set_seen_instances(instances(session));
    if !preview.is_null() {
        tool.set_seen_contents(contents(session));
    }
    tool.set_ready(preview["valid"] == true && !tool.get_refused());
    let objects = payload["objects"].as_array().map_or(0, Vec::len);
    let faces = payload["sides"].as_u64().unwrap_or_default() as usize;
    let narrowed = preview["narrowed_references"].as_u64().unwrap_or_default() as usize;
    tool.set_contents(if objects == 0 {
        SharedString::default()
    } else {
        [
            Some(count(objects, "object", "objects")),
            (faces > 0).then(|| count(faces, "face", "faces")),
            narrowed_links_note(narrowed),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
        .into()
    });
    let restores = restores_names(tool, session);
    if !tool.get_restore_names() {
        tool.set_promised_old_names(false);
    } else if restores && preview["valid"] == true {
        tool.set_promised_old_names(true);
    }
    let link_count = |key: &str| payload[key].as_u64().unwrap_or_default();
    let outside_links = link_count("external_link_count")
        - if restores {
            0
        } else {
            link_count("external_link_count_only_with_cut_names")
        };
    tool.set_outside_links(outside_links as i32);
    let in_preview = preview["instances_error"].as_str();
    let in_preview = in_preview.filter(|_| preview["valid"] == true);
    let problem = in_preview.or(payload["instances_error"].as_str());
    let notice = problem.map(Session::notice_of);
    let not_found = match notice {
        Some(_) => "not found",
        None => "not in this map",
    };
    let mut listed = 0;
    let mut lines = Vec::new();
    for link in payload["external_links"].as_array().into_iter().flatten() {
        if link["only_with_cut_names"] == true && !restores {
            continue;
        }
        listed += 1;
        let line = format!(
            "{} → {}",
            link["target"].as_str().unwrap_or_default(),
            match link["destination_match_count"].as_u64().unwrap_or_default() {
                0 => not_found.to_owned(),
                matches => format!(
                    "{} in this map",
                    count(matches as usize, "object", "objects")
                ),
            }
        );
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    if outside_links > listed {
        lines.push(format!(
            "and {}",
            count((outside_links - listed) as usize, "more link", "more links")
        ));
    }
    tool.set_links(lines.join("\n").into());
    let name = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let renames = preview["result"]["names"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| (name(&entry["before"]), name(&entry["after"])))
        .filter(|(before, after)| before != after)
        .map(|(before, after)| format!("{before} → {after}"))
        .collect::<Vec<_>>();
    tool.set_instances_notice(notice.unwrap_or_default().into());
    tool.set_renames(renames.join("\n").into());
}

fn follow_replacement(tool: &PasteTool, session: &mut Session) -> bool {
    let changed = session.lost_prefab_preview()
        || session.paste_token().is_some() && tool.get_token() != token(session);
    if !changed {
        return false;
    }
    tool.set_preview_due(false);
    let Some(options) = session.paste_options() else {
        tool.set_ready(false);
        tool.set_renames("".into());
        tool.set_instances_notice("".into());
        tool.set_outside_links(0);
        tool.set_can_restore(false);
        tool.set_message(removal_message(session).into());
        return true;
    };
    tool.set_import_failed(false);
    load(tool, &options);
    session.show_paste_preview();
    present(tool, session);
    tool.set_held(tool.get_held() + 1);
    tool.set_message("The preview changed. Check the settings, then click Paste again.".into());
    true
}

fn preview(tool: &PasteTool, session: &mut Session) {
    if follow_replacement(tool, session) {
        return;
    }
    let imported = if tool.get_import_failed() {
        session.update_clipboard(Actor::User)
    } else {
        Ok(())
    };
    tool.set_import_failed(imported.is_err());
    let result = imported
        .and_then(|()| options(tool, session))
        .and_then(|options| {
            let snapshot = session.clipboard_stamp();
            session.preview_paste(options, &snapshot)
        });
    let changed = if result.is_err() {
        None
    } else if tool.get_seen_contents() != contents(session) {
        Some("The clipboard changed. Check the preview, then click Paste.")
    } else if tool.get_restore_names() && loses_old_names(tool, session) {
        tool.set_promised_old_names(false);
        Some(NEW_NAMES)
    } else {
        None
    };
    tool.set_refused(result.is_err());
    session.set_paste_refused(result.is_err());
    let is_previewed = result.is_ok();
    tool.set_message(result.err().unwrap_or_default().into());
    let seen_instances = tool.get_seen_instances();
    present(tool, session);
    let is_new = is_previewed
        && session.show_paste_preview().unwrap_or_else(|| {
            tool.get_outside_links() > 0
                && !seen_instances.is_empty()
                && seen_instances != tool.get_seen_instances()
        });
    if let Some(changed) = changed.or(is_new.then_some(INSTANCE_CHANGED)) {
        tool.set_held(tool.get_held() + 1);
        tool.set_message(changed.into());
    }
}

/// The panel closes only what it shows.
fn cancel(tool: &PasteTool, session: &mut Session) {
    if tool.get_token() == token(session) {
        discard_preview(session);
    }
}

pub fn discard_preview(session: &mut Session) {
    if let Some(token) = session.paste_token() {
        let _ = session.cancel_paste(token);
    }
}

pub fn open(app: &AppWindow, session: &mut Session) {
    let tool = app.global::<PasteTool>();
    tool.set_message("".into());
    tool.set_preview_due(false);
    tool.set_held(0);
    tool.set_promised_old_names(false);
    tool.set_import_failed(false);
    tool.set_seen_instances("".into());
    session.forget_shown_paste();
    if let Some(options) = session.paste_options() {
        load(&tool, &options);
        present(&tool, session);
        session.show_paste_preview();
        return;
    }
    match session.paste_at_source_options(Actor::User) {
        Ok(options) => {
            tool.set_seen_contents(contents(session));
            load(&tool, &options);
            preview(&tool, session);
        }
        Err(error) => {
            tool.set_seen_contents("".into());
            tool.set_import_failed(true);
            present(&tool, session);
            tool.set_message(error.into());
        }
    }
}

pub fn settle(app: &AppWindow, session: &mut Session) {
    let size = (
        app.get_viewport_width().round().max(1.0) as u32,
        app.get_viewport_height().round().max(1.0) as u32,
    );
    let pointer = Pointer {
        position: DVec2::new(f64::from(size.0), f64::from(size.1)) * 0.5,
        size,
    };
    let camera = session.camera();
    let _ = place(&app.global::<PasteTool>(), session, camera, pointer);
}

pub fn refresh(tool: &PasteTool, session: &mut Session, may_renew: bool) {
    if follow_replacement(tool, session) || tool.get_preview_due() {
        return;
    }
    session.look_at_instances();
    let removed = session.paste_token().is_none() && !tool.get_token().is_empty();
    if may_renew && !removed && session.paste_is_behind() {
        preview(tool, session);
        return;
    }
    if tool.get_stamp() == session.clipboard_stamp()
        && tool.get_seen_instances() == instances(session)
    {
        tool.set_ready(session.paste_options().is_some() && !tool.get_refused());
        return;
    }
    if removed {
        tool.set_refused(false);
        session.set_paste_refused(false);
        tool.set_held(tool.get_held() + 1);
        tool.set_message(PREVIEW_REMOVED.into());
    }
    present(tool, session);
}

/// Works with the settings of the preview, because its bounds belong to them.
fn move_to(
    tool: &PasteTool,
    session: &mut Session,
    camera: render::Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let (options, (mins, maxs)) = session
        .paste_options()
        .zip(session.paste_preview_bounds())
        .ok_or("Fix the settings in the panel first.")?;
    let base = ((mins + maxs) * 0.5).with_z(mins.z);
    let target = resting_point(session, camera, pointer, [mins, maxs])?;
    let spatial = session.spatial();
    let mut moved = target.point - base;
    if spatial.snap {
        for axis in target.along {
            moved[axis] = (moved[axis] / spatial.grid_size).round() * spatial.grid_size;
        }
    }
    let placed = (options.offset + moved) * STEPS_PER_UNIT;
    set_vector(tool, OFFSET, placed.round() / STEPS_PER_UNIT);
    Ok(())
}

pub fn place(
    tool: &PasteTool,
    session: &mut Session,
    camera: render::Camera,
    pointer: Pointer,
) -> Result<(), String> {
    if follow_replacement(tool, session) {
        return Ok(());
    }
    if tool.get_import_failed() {
        preview(tool, session);
        return Ok(());
    }
    let had_other_settings = tool.get_refused();
    move_to(tool, session, camera, pointer)?;
    preview(tool, session);
    if had_other_settings && !tool.get_refused() {
        move_to(tool, session, camera, pointer)?;
        preview(tool, session);
    }
    Ok(())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<PasteTool>();
    tool.on_preview({
        let link = link.clone();
        move || {
            link.with(|app, session| preview(&app.global::<PasteTool>(), session));
        }
    });
    tool.on_use_original_place({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<PasteTool>();
                set_vector(&tool, OFFSET, DVec3::ZERO);
                preview(&tool, session);
            });
        }
    });
    tool.on_show_in_view({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<PasteTool>();
                if follow_replacement(&tool, session) {
                    return;
                }
                let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
                if let Err(error) = session.frame_paste_preview(aspect) {
                    tool.set_message(error.into());
                }
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<PasteTool>();
                if tool.get_preview_due() {
                    tool.set_preview_due(false);
                    preview(&tool, session);
                } else if tool.get_token() != token(session) {
                    refresh(&tool, session, true);
                    return false;
                }
                let Some(token) = session
                    .paste_token()
                    .filter(|_| tool.get_ready() && tool.get_held() == 0)
                else {
                    return false;
                };
                match session.apply_paste(Actor::User, token) {
                    Ok(_) => true,
                    Err(_) if session.paste_token() != Some(token) => {
                        refresh(&tool, session, true);
                        false
                    }
                    Err(error) => {
                        if !session.may_renew(&[PASTE]) {
                            pause(app, session, &error);
                            return false;
                        }
                        preview(&tool, session);
                        if !tool.get_refused() {
                            tool.set_message(error.into());
                        }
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
        link.with(|app, session| cancel(&app.global::<PasteTool>(), session));
        link.finish();
    });
}
