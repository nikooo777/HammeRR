use std::{cell::Cell, rc::Rc};

use glam::DVec3;
use slint::ComponentHandle;

use crate::docked_tool::{Link, check_same_map, pick_point, point_label};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session, measurements::Request};
use crate::{AppWindow, MeasureTool};

const METERS_PER_UNIT: f64 = 0.01905;

type Ends = [Cell<Option<DVec3>>; 2];

pub struct Controller {
    app: slint::Weak<AppWindow>,
    generation: Rc<Cell<u64>>,
    ends: Rc<Ends>,
}

fn units(value: f64) -> f64 {
    (value * 100.0).round() / 100.0 + 0.0
}

fn show(tool: &MeasureTool, session: &mut Session, ends: &Ends) {
    let label = |end: &Cell<Option<DVec3>>| end.get().map(point_label).unwrap_or_default();
    tool.set_start(label(&ends[0]).into());
    tool.set_end(label(&ends[1]).into());
    session.set_marked_points(ends.iter().filter_map(Cell::get).collect());
    let (Some(start), Some(end)) = (ends[0].get(), ends[1].get()) else {
        tool.set_distance("".into());
        return;
    };
    let along = (end - start).abs();
    let distance = start.distance(end);
    tool.set_distance(format!("{} units", units(distance)).into());
    tool.set_real_size(format!("{:.2} m", distance * METERS_PER_UNIT).into());
    tool.set_along(
        format!(
            "X {} · Y {} · Z {}",
            units(along.x),
            units(along.y),
            units(along.z)
        )
        .into(),
    );
    tool.set_flat_distance(format!("{} units", units(along.truncate().length())).into());
}

fn keep(session: &mut Session, start: DVec3, end: DVec3) -> Result<String, String> {
    let kept = session.measurements()?.measurements;
    let name = (1..)
        .map(|number| format!("Ruler {number}"))
        .find(|name| kept.iter().all(|ruler| ruler.name != *name))
        .unwrap_or_default();
    let snapshot = session.measurement_stamp();
    let report = session.preview_measurement(
        Actor::User,
        Request {
            id: None,
            name: name.clone(),
            start,
            end,
        },
        &snapshot,
    )?;
    let token = report["draft"]["token"]
        .as_u64()
        .ok_or("The ruler could not be saved.")?;
    let applied = session.apply_measurement(Actor::User, token);
    if applied.is_err() {
        let _ = session.cancel_measurement(Actor::User, token);
    }
    applied.map(|_| name)
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let (link, generation) = Link::for_drawing(app, access);
        let ends = Rc::new(Ends::default());
        let tool = app.global::<MeasureTool>();
        tool.on_keep({
            let (link, ends) = (link.clone(), ends.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<MeasureTool>();
                    let (Some(start), Some(end)) = (ends[0].get(), ends[1].get()) else {
                        return;
                    };
                    match keep(session, start, end) {
                        Ok(name) => {
                            tool.set_message("".into());
                            tool.set_summary(format!("Saved as {name} in the map.").into());
                        }
                        Err(error) => tool.set_message(error.into()),
                    }
                });
            }
        });
        tool.on_cancel(move || {
            link.with(|_, session| session.set_marked_points(Vec::new()));
            link.finish();
        });
        Self {
            app: app.as_weak(),
            generation,
            ends,
        }
    }

    pub fn refresh(&self, session: &mut Session) {
        if self.generation.get() != session.document_generation() {
            self.open(session);
        }
    }

    pub fn open(&self, session: &mut Session) {
        self.generation.set(session.document_generation());
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<MeasureTool>();
        for end in self.ends.iter() {
            end.set(None);
        }
        tool.set_next_end(0);
        tool.set_message("".into());
        tool.set_summary("".into());
        show(&tool, session, &self.ends);
    }

    pub fn place(
        &self,
        session: &mut Session,
        camera: render::Camera,
        pointer: Pointer,
    ) -> Result<(), String> {
        check_same_map(session, self.generation.get())?;
        let Some(app) = self.app.upgrade() else {
            return Ok(());
        };
        let tool = app.global::<MeasureTool>();
        let plane = session.measuring_plane(camera, pointer)?;
        let point = pick_point(session, camera, pointer, plane)?;
        let end = tool.get_next_end().clamp(0, 1) as usize;
        self.ends[end].set(Some(point));
        if end == 0 && tool.get_distance().is_empty() {
            self.ends[1].set(None);
        }
        tool.set_next_end(1 - end as i32);
        tool.set_message("".into());
        tool.set_summary("".into());
        show(&tool, session, &self.ends);
        Ok(())
    }
}
