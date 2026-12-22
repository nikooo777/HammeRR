use glam::{DVec2, DVec3};
use map_core::transfer::Options;
use serde_json::Value;
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::{Link, resting_point};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session};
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

fn options(tool: &PasteTool) -> Result<Options, String> {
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
        restore_names: tool.get_can_restore() && tool.get_restore_names(),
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
}

fn present(tool: &PasteTool, session: &Session) {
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
    tool.set_ready(preview["valid"] == true);
    let objects = payload["objects"].as_array().map_or(0, Vec::len);
    let faces = payload["sides"].as_u64().unwrap_or_default() as usize;
    tool.set_contents(match (objects, faces) {
        (0, _) => SharedString::default(),
        (_, 0) => count(objects, "object", "objects").into(),
        _ => format!(
            "{} · {}",
            count(objects, "object", "objects"),
            count(faces, "face", "faces")
        )
        .into(),
    });
    let links = payload["external_links"].as_array();
    tool.set_outside_links(links.map_or(0, Vec::len) as i32);
    tool.set_links(
        links
            .into_iter()
            .flatten()
            .map(|link| {
                let matches = link["destination_matches"].as_array().map_or(0, Vec::len);
                format!(
                    "{} → {}",
                    link["target"].as_str().unwrap_or_default(),
                    match matches {
                        0 => "not in this map".to_owned(),
                        matches => format!("{} in this map", count(matches, "object", "objects")),
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
    let name = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    tool.set_renames(
        preview["result"]["names"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| (name(&entry["before"]), name(&entry["after"])))
            .filter(|(before, after)| before != after)
            .map(|(before, after)| format!("{before} → {after}"))
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
}

fn preview(tool: &PasteTool, session: &mut Session) {
    let result = options(tool).and_then(|options| {
        let snapshot = session.clipboard_stamp();
        session.preview_paste(options, &snapshot)
    });
    present(tool, session);
    match result {
        Ok(_) => tool.set_message("".into()),
        Err(error) => {
            tool.set_ready(false);
            tool.set_message(error.into());
        }
    }
}

fn cancel(session: &mut Session) {
    if let Some(token) = session.clipboard_report()["preview"]["token"].as_u64() {
        let _ = session.cancel_paste(token);
    }
}

pub fn open(app: &AppWindow, session: &mut Session) {
    let tool = app.global::<PasteTool>();
    tool.set_message("".into());
    if let Some(options) = session.paste_options() {
        load(&tool, &options);
        present(&tool, session);
        return;
    }
    match session.paste_at_source_options(Actor::User) {
        Ok(options) => {
            load(&tool, &options);
            preview(&tool, session);
        }
        Err(error) => {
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

pub fn refresh(tool: &PasteTool, session: &Session) {
    present(tool, session);
}

pub fn place(
    tool: &PasteTool,
    session: &mut Session,
    camera: render::Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let (mins, maxs) = session
        .paste_preview_bounds()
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
    let placed = (offset(tool)? + moved) * STEPS_PER_UNIT;
    set_vector(tool, OFFSET, placed.round() / STEPS_PER_UNIT);
    preview(tool, session);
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
                let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
                if let Err(error) = session.frame_paste_preview(aspect) {
                    app.global::<PasteTool>().set_message(error.into());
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
                }
                let token = session.clipboard_report()["preview"]["token"]
                    .as_u64()
                    .filter(|_| tool.get_ready());
                let Some(token) = token else {
                    return false;
                };
                match session.apply_paste(Actor::User, token) {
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
        link.with(|_, session| cancel(session));
        link.finish();
    });
}
