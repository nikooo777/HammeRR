use std::cell::Cell;

use glam::DVec3;
use map_core::primitive::Axis;
use render::Camera;
use slint::ComponentHandle;

use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{DrawingPlane, Pointer, Session};
use crate::{AppWindow, DuePreview};

pub const PREVIEW_REMOVED: &str =
    "Another action removed the preview. Change a setting to see it again.";
const OTHER_MAP: &str = "Another map was opened. Check the tool, then try again.";

const DRAWN_TOOL_TEXTURES: [&str; 3] =
    ["tools/toolsnodraw", "tools/toolsskybox", "tools/toolsskip"];

pub fn drawing_material(selected: &str) -> &str {
    if selected.starts_with("tools/") && !DRAWN_TOOL_TEXTURES.contains(&selected) {
        editor_core::session::brush_batch::DEFAULT_MATERIAL
    } else {
        selected
    }
}

/// The preview comes back when nothing else is open any more, or with another
/// setting.
pub fn pause(app: &AppWindow, reason: &str) {
    let shown = app.global::<DuePreview>();
    shown.set_reason(reason.into());
    shown.set_paused(true);
}

pub fn check_same_map(session: &Session, generation: u64) -> Result<(), String> {
    if session.document_generation() == generation {
        Ok(())
    } else {
        Err(OTHER_MAP.into())
    }
}

pub fn selection_stamp(session: &Session) -> String {
    format!(
        "{}:{}:{:?}",
        session.document_generation(),
        session.document().revision(),
        session.selected_ids()
    )
}

pub fn has_same_selection(before: &str, now: &str) -> bool {
    let without_revision = |stamp: &str| {
        let (generation, rest) = stamp.split_once(':')?;
        let (_, selected) = rest.split_once(':')?;
        Some((generation.to_owned(), selected.to_owned()))
    };
    without_revision(before) == without_revision(now)
}

pub struct RestingPoint {
    pub point: DVec3,
    pub along: [usize; 2],
}

#[derive(Clone)]
pub struct Link {
    app: slint::Weak<AppWindow>,
    document: DocumentContinuation,
}

impl Link {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        Self {
            app: app.as_weak(),
            document: access.downgrade(),
        }
    }

    pub fn with<R>(&self, body: impl FnOnce(&AppWindow, &mut Session) -> R) -> Option<R> {
        let app = self.app.upgrade()?;
        match self
            .document
            .upgrade()
            .and_then(|access| access.with_session(|session| Ok(body(&app, session))))
        {
            Ok(result) => Some(result),
            Err(error) => {
                app.set_message(error.into());
                None
            }
        }
    }

    pub fn access(&self) -> Option<DocumentAccess> {
        self.document.upgrade().ok()
    }

    pub fn report(&self, message: &str) {
        if let Some(app) = self.app.upgrade() {
            app.set_message(message.into());
        }
    }

    pub fn finish(&self) {
        if let Some(app) = self.app.upgrade() {
            app.invoke_finish_tool();
        }
    }
}

#[derive(Default)]
pub struct HiddenTint(Cell<bool>);

impl HiddenTint {
    pub fn hide(&self, session: &mut Session) {
        if session.view().selection_tint {
            self.0.set(true);
            show_tint(session, false);
        }
    }

    pub fn restore(&self, session: &mut Session) {
        if self.0.take() {
            show_tint(session, true);
        }
    }
}

fn show_tint(session: &mut Session, shown: bool) {
    let mut view = session.view();
    if view.selection_tint != shown {
        view.selection_tint = shown;
        let _ = session.set_view(view);
    }
}

pub fn resting_point(
    session: &mut Session,
    camera: Camera,
    pointer: Pointer,
    [mins, maxs]: [DVec3; 2],
) -> Result<RestingPoint, String> {
    let plane = session.polygon_drawing_plane(camera, pointer)?;
    let corner = session.polygon_corner_at(camera, pointer, plane.axis, plane.position)?;
    let size = maxs - mins;
    let [u, v, w] = plane.axis.indices();
    let mut point = ((mins + maxs) * 0.5).with_z(mins.z);
    point[u] = corner.x;
    point[v] = corner.y;
    if camera.projection.axes().is_none() {
        point[w] = plane.position
            + match (plane.axis, plane.outward < 0.0) {
                (Axis::Z, false) => 0.0,
                (Axis::Z, true) => -size.z,
                _ => plane.outward * size[w] * 0.5,
            };
    }
    Ok(RestingPoint {
        point,
        along: [u, v],
    })
}

pub fn pick_point(
    session: &mut Session,
    camera: Camera,
    pointer: Pointer,
    plane: DrawingPlane,
) -> Result<DVec3, String> {
    let corner = session.polygon_corner_at(camera, pointer, plane.axis, plane.position)?;
    let [u, v, w] = plane.axis.indices();
    let mut point = DVec3::ZERO;
    point[u] = corner.x;
    point[v] = corner.y;
    point[w] = plane.position;
    Ok(point)
}

pub fn point_label(point: DVec3) -> String {
    point
        .to_array()
        .map(|value| format!("{}", (value * 10.0).round() / 10.0 + 0.0))
        .join("  ")
}
