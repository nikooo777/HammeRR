use glam::DVec3;
use map_core::primitive::{Axis, Shape, Spec};
use render::Camera;
use slint::ComponentHandle;
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::{Link, resting_point};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session};
use crate::{AppWindow, ShapeTool, ui::preview_image};

fn number(value: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| "Enter numbers only.".into())
}

fn dimension(value: f64) -> String {
    format!("{value:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

fn bounds(tool: &ShapeTool) -> Result<[DVec3; 2], String> {
    let size = DVec3::new(
        number(&tool.get_size_x())?,
        number(&tool.get_size_y())?,
        number(&tool.get_size_z())?,
    );
    let base = DVec3::new(
        number(&tool.get_base_x())?,
        number(&tool.get_base_y())?,
        number(&tool.get_base_z())?,
    );
    let mins = base - DVec3::new(size.x, size.y, 0.0) * 0.5;
    Ok([mins, mins + size])
}

fn set_base(tool: &ShapeTool, base: DVec3) {
    tool.set_base_x(format_number(base.x).into());
    tool.set_base_y(format_number(base.y).into());
    tool.set_base_z(format_number(base.z).into());
}

fn spec(tool: &ShapeTool) -> Result<Spec, String> {
    let [mins, maxs] = bounds(tool)?;
    let mut spec = Spec {
        shape: match tool.get_shape() {
            0 => Shape::Wedge,
            1 => Shape::Cylinder,
            2 => Shape::Cone,
            3 => Shape::Sphere,
            4 => Shape::Arch,
            _ => return Err("Choose a shape".into()),
        },
        axis: match tool.get_axis() {
            0 => Axis::X,
            1 => Axis::Y,
            2 => Axis::Z,
            _ => return Err("Choose an axis".into()),
        },
        mins,
        maxs,
        segments: tool.get_segments().max(0) as u32,
        bands: tool.get_bands().max(0) as u32,
        material: tool.get_material().into(),
        ..Spec::default()
    };
    if spec.shape == Shape::Arch {
        spec.inset = number(&tool.get_inset())?;
        spec.start_angle = number(&tool.get_start_angle())?;
        spec.sweep_angle = number(&tool.get_sweep_angle())?;
    }
    spec.validate().map_err(|error| error.to_string())?;
    Ok(spec)
}

fn load(tool: &ShapeTool, spec: &Spec) {
    tool.set_shape(match spec.shape {
        Shape::Wedge => 0,
        Shape::Cylinder => 1,
        Shape::Cone => 2,
        Shape::Sphere => 3,
        Shape::Arch => 4,
        Shape::Polygon => unreachable!("Polygons have their own drawing controls"),
    });
    tool.set_axis(match spec.axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    });
    tool.set_segments(spec.segments as i32);
    tool.set_bands(spec.bands as i32);
    let size = spec.maxs - spec.mins;
    tool.set_size_x(format_number(size.x).into());
    tool.set_size_y(format_number(size.y).into());
    tool.set_size_z(format_number(size.z).into());
    let center = (spec.mins + spec.maxs) * 0.5;
    set_base(tool, center.with_z(spec.mins.z));
    tool.set_inset(format_number(spec.inset).into());
    tool.set_start_angle(format_number(spec.start_angle).into());
    tool.set_sweep_angle(format_number(spec.sweep_angle).into());
    tool.set_material(spec.material.clone().into());
}

fn source(session: &Session) -> String {
    format!(
        "{}:{}",
        session.document_generation(),
        session.document().revision()
    )
}

pub fn show_material(tool: &ShapeTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn refresh(tool: &ShapeTool, session: &Session) {
    let Some(preview) = session.primitive_preview() else {
        tool.set_token("".into());
        tool.set_ready(false);
        tool.set_summary("".into());
        return;
    };
    if preview.spec.shape == Shape::Polygon {
        tool.set_token("".into());
        tool.set_ready(false);
        tool.set_message("A polygon is being drawn. Finish it in Draw polygon… first.".into());
        return;
    }
    let token = preview.token.to_string();
    if tool.get_token() != token {
        load(tool, &preview.spec);
        tool.set_token(token.into());
        tool.set_message("".into());
        tool.set_preview_due(false);
        show_material(tool, session);
    }
    tool.set_ready(!tool.get_preview_due());
    let faces = preview
        .ids
        .iter()
        .filter_map(|id| match id {
            map_core::ObjectId::Solid(id) => Some(preview.document.solid(*id)?.sides.len()),
            map_core::ObjectId::Entity(_) => None,
        })
        .sum::<usize>();
    let size = preview.bounds[1] - preview.bounds[0];
    tool.set_summary(
        format!(
            "{} · {} · {} × {} × {}",
            count(preview.ids.len(), "brush", "brushes"),
            count(faces, "face", "faces"),
            dimension(size.x),
            dimension(size.y),
            dimension(size.z)
        )
        .into(),
    );
}

pub fn refresh_changed(tool: &ShapeTool, session: &Session) {
    refresh(tool, session);
    let source = source(session);
    if tool.get_source() != source {
        tool.set_source(source.into());
        if tool.get_token().is_empty() || session.primitive_preview_is_outdated() {
            tool.set_preview_due(true);
        }
    }
}

pub fn open(tool: &ShapeTool, session: &mut Session, material: &str) {
    if session.primitive_preview().is_none() {
        let mut spec = Spec {
            shape: Shape::Cylinder,
            material: material.into(),
            ..Spec::default()
        };
        if let Some((mins, maxs)) = session.selection_bounds()
            && (maxs - mins)
                .cmpge(DVec3::splat(map_core::primitive::MIN_SIZE))
                .all()
        {
            spec.mins = mins;
            spec.maxs = maxs;
        } else {
            let origin = session.placement_origin();
            spec.mins = origin - DVec3::new(64.0, 64.0, 0.0);
            spec.maxs = origin + DVec3::new(64.0, 64.0, 128.0);
        }
        load(tool, &spec);
        tool.set_preview_due(true);
    }
    tool.set_message("".into());
    tool.set_source(source(session).into());
    show_material(tool, session);
    refresh(tool, session);
}

fn token(tool: &ShapeTool) -> Result<u64, String> {
    tool.get_token()
        .parse()
        .map_err(|_| "The shape has no preview yet.".into())
}

fn edited(tool: &ShapeTool) {
    tool.set_ready(false);
    tool.set_message("".into());
    tool.set_preview_due(true);
}

fn preview(tool: &ShapeTool, session: &mut Session) -> Result<(), String> {
    let spec = spec(tool)?;
    session.create_primitive(Actor::User, spec, true)?;
    if let Some(preview) = session.primitive_preview() {
        tool.set_token(preview.token.to_string().into());
    }
    Ok(())
}

pub fn choose_material(tool: &ShapeTool, session: &mut Session, material: &str) {
    tool.set_material(material.into());
    show_material(tool, session);
    edited(tool);
}

fn drop_draft(tool: &ShapeTool, session: &mut Session) {
    if let Ok(token) = token(tool) {
        let _ = session.cancel_primitive_preview(token);
    }
    tool.set_token("".into());
    tool.set_ready(false);
}

pub fn place(
    tool: &ShapeTool,
    session: &mut Session,
    camera: Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let target = resting_point(session, camera, pointer, bounds(tool)?)?;
    set_base(tool, target.point);
    edited(tool);
    Ok(())
}

pub fn bind_with_access(app: &AppWindow, access: &DocumentAccess) {
    let link = Link::new(app, access);
    let tool = app.global::<ShapeTool>();
    tool.on_edited({
        let link = link.clone();
        move || {
            link.with(|app, _| edited(&app.global::<ShapeTool>()));
        }
    });
    tool.on_use_view({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<ShapeTool>();
                set_base(&tool, session.placement_origin());
                edited(&tool);
            });
        }
    });
    tool.on_preview_shape({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<ShapeTool>();
                let result = preview(&tool, session);
                if result.is_err() {
                    drop_draft(&tool, session);
                }
                show_material(&tool, session);
                refresh(&tool, session);
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_apply({
        let link = link.clone();
        move || {
            let applied = link.with(|app, session| {
                let tool = app.global::<ShapeTool>();
                match token(&tool)
                    .and_then(|token| session.commit_primitive_preview(Actor::User, token))
                {
                    Ok(_) => true,
                    Err(error) => {
                        refresh(&tool, session);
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
    tool.on_focus_preview({
        let link = link.clone();
        move || {
            link.with(|app, session| {
                let tool = app.global::<ShapeTool>();
                let aspect =
                    (app.get_viewport_width() / app.get_viewport_height().max(1.0)).max(0.01);
                let result =
                    token(&tool).and_then(|token| session.frame_primitive_preview(token, aspect));
                tool.set_message(result.err().unwrap_or_default().into());
            });
        }
    });
    tool.on_cancel(move || {
        link.with(|app, session| drop_draft(&app.global::<ShapeTool>(), session));
        link.finish();
    });
}
