use std::{cell::Cell, rc::Rc};

use glam::DVec3;
use map_core::primitive::Axis;
use render::Camera;
use slint::ComponentHandle;

use crate::AppWindow;
use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::{DrawingPlane, Pointer, Session};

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

pub fn number(value: &str, name: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

pub fn optional_number(value: &str, name: &str) -> Result<Option<f64>, String> {
    (!value.trim().is_empty())
        .then(|| number(value, name))
        .transpose()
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
    drawing_map: Option<Rc<Cell<u64>>>,
}

impl Link {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        Self {
            app: app.as_weak(),
            document: access.downgrade(),
            drawing_map: None,
        }
    }

    pub fn for_drawing(app: &AppWindow, access: &DocumentAccess) -> (Self, Rc<Cell<u64>>) {
        let generation = Rc::new(Cell::new(0));
        let mut link = Self::new(app, access);
        link.drawing_map = Some(generation.clone());
        (link, generation)
    }

    pub fn with<R>(&self, body: impl FnOnce(&AppWindow, &mut Session) -> R) -> Option<R> {
        let app = self.app.upgrade()?;
        let result = self.document.upgrade().and_then(|access| {
            access.with_session(|session| {
                if let Some(generation) = &self.drawing_map {
                    check_same_map(session, generation.get())?;
                }
                Ok(body(&app, session))
            })
        });
        match result {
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

pub const WAITS_TO_START: &str =
    "An agent has something open in the view. This tool starts when that is closed.";

/// Some tools change what is selected when they open. That would end what agents
/// began, so it waits for them.
#[derive(Default)]
pub struct SelectionStart(Cell<bool>);

impl SelectionStart {
    pub fn may_begin(&self, session: &Session) -> bool {
        self.0.set(session.has_agent_work_at_risk(&[]));
        !self.0.get()
    }

    pub fn ends_waiting(&self, session: &Session) -> bool {
        self.0.get() && self.may_begin(session)
    }

    pub fn is_waiting(&self) -> bool {
        self.0.get()
    }

    pub fn forget(&self) {
        self.0.set(false);
    }
}

/// The choice of the user comes back unless somebody chose anew meanwhile.
#[derive(Default)]
pub struct HiddenTint(Cell<Option<u64>>);

impl HiddenTint {
    pub fn hide(&self, session: &mut Session) {
        if session.view().selection_tint {
            show_tint(session, false);
            self.0.set(Some(session.tint_choices()));
        }
    }

    pub fn restore(&self, session: &mut Session) {
        if self.0.take() == Some(session.tint_choices()) {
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

pub fn face_label(brush: Option<u32>, side: u32, normal: Option<DVec3>) -> String {
    let prefix = brush.map_or_else(String::new, |id| format!("Brush {id} · "));
    let direction = match normal {
        Some(n) if n.z > 0.999 => "Top (+Z)",
        Some(n) if n.z < -0.999 => "Bottom (−Z)",
        Some(n) if n.x > 0.999 => "Right (+X)",
        Some(n) if n.x < -0.999 => "Left (−X)",
        Some(n) if n.y > 0.999 => "Back (+Y)",
        Some(n) if n.y < -0.999 => "Front (−Y)",
        Some(n) => {
            let axes = [("X", n.x), ("Y", n.y), ("Z", n.z)]
                .into_iter()
                .filter(|(_, value)| value.abs() > 1e-6)
                .map(|(axis, value)| format!("{}{axis}", if value < 0.0 { "−" } else { "+" }))
                .collect::<Vec<_>>()
                .join(" ");
            return format!("{prefix}Face {side} ({axes})");
        }
        None => "Unknown direction",
    };
    format!("{prefix}{direction} · face {side}")
}
