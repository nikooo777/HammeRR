use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct SpatialSource {
    generation: u64,
    projection: Projection,
    settings: spatial::Settings,
    takeovers: u64,
}

impl SpatialSource {
    fn current(session: &Session) -> Self {
        Self {
            generation: session.document_generation(),
            projection: session.camera().projection,
            settings: session.spatial(),
            takeovers: session.outside_changes().takeovers,
        }
    }

    pub(super) fn edited(self, app: &AppWindow) -> bool {
        entered_values(app, false).and_then(|values| self.settings.updated(values))
            != Ok(self.settings)
    }
}

fn entered_values(app: &AppWindow, match_selection: bool) -> Result<spatial::Update, String> {
    use crate::docked_tool::number;
    let mut update = spatial::Update {
        grid_size: Some(number(&app.get_grid_size(), "grid spacing")?),
        ..Default::default()
    };
    if !match_selection {
        update.elevation = Some(number(&app.get_brush_elevation(), "start coordinate")?);
        update.depth = Some(number(&app.get_brush_depth(), "brush depth")?);
    }
    Ok(update)
}

pub(super) fn refresh_spatial_fields(app: &AppWindow, ui: &mut Ui, session: &Session) {
    let source = SpatialSource::current(session);
    if ui.seen_spatial == Some(source) {
        return;
    }
    if ui.seen_spatial.is_some_and(|previous| previous.edited(app)) {
        app.set_message("Drawing settings changed. Check Grid, Start and Depth.".into());
    }
    ui.seen_spatial = Some(source);
    let settings = source.settings;
    app.set_grid_size(settings.grid_size.to_string().into());
    app.set_brush_elevation(settings.elevation.to_string().into());
    app.set_brush_depth(settings.depth.to_string().into());
    if app.get_docked_tool() == DockedTool::Polygon {
        polygon_ui::follow_grid(&app.global::<PolygonTool>(), session);
    }
}

pub(super) fn refresh_spatial(app: &AppWindow, session: &Session) {
    refresh_interaction(app, session);
    refresh_clip(app, session);
    let settings = session.spatial();
    grid_defaults_ui::refresh_status(app, session);
    pivot_defaults_ui::refresh_status(app, session);
    let projection = session.camera().projection;
    app.set_projection_index(projection.index() as i32);
    app.set_surface_view(session.viewport_surface(&session.camera()).index());
    let plane = session.grid_drawing_plane(projection);
    app.set_workplane_axis(plane.axis.name().to_ascii_uppercase().into());
    app.set_grid_visible(settings.grid_visible);
    app.set_snap_grid(settings.snap);
    app.set_drawing_block(settings.draw_block);
    app.set_brush_preview(
        session
            .block_preview()
            .map(|(mins, maxs)| {
                let size = maxs - mins;
                format!(
                    "{} × {} × {} units · release to place · Esc cancels",
                    size.x, size.y, size.z
                )
            })
            .unwrap_or_default()
            .into(),
    );
}

pub(super) fn apply_spatial(app: &AppWindow, ui: &mut Ui, session: &mut Session) -> bool {
    update_spatial(app, ui, session, false)
}

pub(super) fn update_spatial(
    app: &AppWindow,
    ui: &mut Ui,
    session: &mut Session,
    match_selection: bool,
) -> bool {
    let result = (|| {
        if ui.seen_spatial != Some(SpatialSource::current(session)) {
            return Err(session::outside_changes::CHANGED_JUST_NOW.to_owned());
        }
        let update = spatial::Update {
            grid_visible: Some(app.get_grid_visible()),
            snap: Some(app.get_snap_grid()),
            ..entered_values(app, match_selection)?
        };
        if match_selection {
            session.match_brush_range(Actor::User, update)
        } else {
            session.set_spatial(Actor::User, update)
        }
    })();
    if let Err(message) = result {
        refresh_spatial_fields(app, ui, session);
        refresh_spatial(app, session);
        app.set_message(message.into());
        return false;
    }
    ui.seen_spatial = None;
    refresh_spatial_fields(app, ui, session);
    refresh_spatial(app, session);
    true
}

pub(super) fn frame_selection(app: &AppWindow, ui: &SharedUi) {
    let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
    let shared = session_of(ui);
    if let Some(mut session) = inspector_session(app, &shared)
        && let Err(message) = session.frame_selection(Actor::User, aspect)
    {
        app.set_message(message.into());
    }
}

pub(super) fn plane_coordinates(
    camera: render::Camera,
    position: (f32, f32),
    size: (f32, f32),
    elevation: f64,
) -> Option<DVec2> {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return None;
    }
    let ndc = (
        position.0 * 2.0 / size.0 - 1.0,
        1.0 - position.1 * 2.0 / size.1,
    );
    let point = camera
        .plane_point(ndc, size.0 / size.1, elevation as f32)?
        .as_dvec3();
    let (horizontal, vertical, _) = camera.projection.axes()?;
    Some(DVec2::new(point[horizontal], point[vertical]))
}

impl BrushDrag {
    pub(super) fn owns_preview(self, session: &Session) -> bool {
        self.epoch == session.brush_epoch()
    }

    pub(super) fn cancel(self, session: &mut Session) {
        if self.owns_preview(session) {
            session.cancel_block_preview();
        }
    }

    pub(super) fn bounds(self, session: &Session, end: DVec2) -> Result<(DVec3, DVec3), String> {
        if !self.owns_preview(session)
            || self.generation != session.document_generation()
            || self.revision != session.document().revision()
            || self.projection != session.camera().projection
        {
            return Err("The brush drag was cancelled or its map/settings changed".into());
        }
        session.drawn_block_bounds(self.projection, self.start, end, None, None)
    }
}

pub(super) fn create_starter_room(app: &AppWindow, ui: &SharedUi) {
    let result = lock(&ui.borrow().session).create_starter_room(Actor::User);
    if let Err(message) = result {
        app.set_message(message.into());
    }
}

pub(super) fn set_block_drawing(app: &AppWindow, session: &mut Session, enabled: bool) {
    if let Err(message) = session.set_block_drawing(Actor::User, enabled) {
        app.set_message(message.into());
    }
}

pub(super) fn prepare_drawing(app: &AppWindow, ui: &SharedUi) -> bool {
    if press_check::refuses_action(app, ui) || !may_open_tool(app, ui) {
        return false;
    }
    let shared = session_of(ui);
    apply_spatial(app, &mut ui.borrow_mut(), &mut lock(&shared))
}

pub(super) fn create_block(app: &AppWindow, ui: &SharedUi) {
    if app.get_drawing_block() && app.get_projection_index() != 0 {
        app.invoke_stop_drawing_block();
        return;
    }
    if !prepare_drawing(app, ui) || !app.invoke_release_viewport_tool() {
        return;
    }
    let shared = session_of(ui);
    let mut ui = ui.borrow_mut();
    let camera = ui.viewport.camera;
    let mut session = lock(&shared);
    if ui.seen_spatial != Some(SpatialSource::current(&session))
        || camera.projection != session.camera().projection
    {
        app.set_message(session::outside_changes::CHANGED_JUST_NOW.into());
    } else if camera.projection != Projection::Perspective {
        set_block_drawing(app, &mut session, true);
        refresh_spatial_fields(app, &mut ui, &session);
    } else if let Err(message) = session.add_view_block(Actor::User, camera, &app.get_material()) {
        app.set_message(message.into());
    }
}
