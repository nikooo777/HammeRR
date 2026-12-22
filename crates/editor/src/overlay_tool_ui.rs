use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use map_core::overlay::{Options, Placement};
use slint::ComponentHandle;
use source_formats::vmf::format_number;

use crate::count::count;
use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::{Actor, OverlaySpot, Pointer, Session, overlay::Request};
use crate::{AppWindow, OverlayTool, ui::preview_image};

const UNITS_PER_TEXEL: f64 = 0.25;
const FALLBACK_SIZE: [f64; 2] = [64.0, 64.0];

struct State {
    token: Cell<Option<u64>>,
    spot: RefCell<Option<OverlaySpot>>,
    texture: Cell<[f64; 2]>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn number(value: &str, name: &str) -> Result<f64, String> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

fn show_material(tool: &OverlayTool, session: &Session, state: &State) {
    let preview = session.material_preview(&tool.get_material()).ok();
    state.texture.set(
        preview
            .as_ref()
            .filter(|preview| !preview.missing && preview.width > 0 && preview.height > 0)
            .map_or(FALLBACK_SIZE, |preview| {
                [preview.width, preview.height].map(|size| f64::from(size) * UNITS_PER_TEXEL)
            }),
    );
    tool.set_material_image(
        preview
            .map(|preview| preview_image(&preview))
            .unwrap_or_default(),
    );
}

fn show_texture_size(tool: &OverlayTool, state: &State) {
    let [width, height] = state.texture.get();
    tool.set_overlay_width(format_number(width).into());
    tool.set_overlay_height(format_number(height).into());
}

fn drop_preview(tool: &OverlayTool, session: &mut Session, state: &State) {
    if let Some(token) = state.token.take() {
        let _ = session.cancel_overlay(Actor::User, token);
    }
    tool.set_ready(false);
}

fn preview(tool: &OverlayTool, session: &mut Session, state: &State) -> Result<(), String> {
    let Some(spot) = *state.spot.borrow() else {
        return Ok(());
    };
    if tool.get_material().trim().is_empty() {
        return Err("Choose a material first.".into());
    }
    let snapshot = session.overlay_stamp();
    let report = session.preview_overlay(
        Actor::User,
        Request {
            source: spot.face,
            options: Options {
                material: tool.get_material().trim().into(),
                ..Options::default()
            },
            water_transition: false,
            placement: Some(Placement {
                center: spot.point,
                size: [
                    number(&tool.get_overlay_width(), "width")?,
                    number(&tool.get_overlay_height(), "height")?,
                ],
                rotation: number(&tool.get_rotation(), "rotation")?,
            }),
        },
        &snapshot,
    )?;
    let draft = &report["draft"];
    state.token.set(draft["token"].as_u64());
    tool.set_ready(true);
    let faces = draft["sources"].as_array().map_or(1, Vec::len);
    tool.set_summary(format!("On {}", count(faces, "face", "faces")).into());
    Ok(())
}

fn show_preview(tool: &OverlayTool, session: &mut Session, state: &State) {
    match preview(tool, session, state) {
        Ok(()) => tool.set_message("".into()),
        Err(error) => {
            drop_preview(tool, session, state);
            tool.set_summary("".into());
            tool.set_message(error.into());
        }
    }
}

fn forget_spot(tool: &OverlayTool, state: &State) {
    state.token.set(None);
    state.spot.take();
    tool.set_placed(false);
    tool.set_ready(false);
    tool.set_message("".into());
}

fn use_material(tool: &OverlayTool, session: &Session, state: &State, material: &str) {
    tool.set_material(material.into());
    show_material(tool, session, state);
    show_texture_size(tool, state);
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State {
            token: Cell::new(None),
            spot: RefCell::new(None),
            texture: Cell::new(FALLBACK_SIZE),
        });
        let tool = app.global::<OverlayTool>();
        tool.on_material_changed({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    show_material(&tool, session, &state);
                    show_texture_size(&tool, &state);
                });
            }
        });
        tool.on_size_changed({
            let (app, state) = (app.as_weak(), state.clone());
            move |width_changed| {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let tool = app.global::<OverlayTool>();
                if !tool.get_keep_proportions() {
                    return;
                }
                let [width, height] = state.texture.get();
                if width_changed {
                    if let Ok(value) = number(&tool.get_overlay_width(), "width") {
                        tool.set_overlay_height(format_number(value * height / width).into());
                    }
                } else if let Ok(value) = number(&tool.get_overlay_height(), "height") {
                    tool.set_overlay_width(format_number(value * width / height).into());
                }
            }
        });
        tool.on_texture_size({
            let (app, state) = (app.as_weak(), state.clone());
            move || {
                if let Some(app) = app.upgrade() {
                    show_texture_size(&app.global::<OverlayTool>(), &state);
                }
            }
        });
        tool.on_turn({
            let app = app.as_weak();
            move || {
                if let Some(app) = app.upgrade() {
                    let tool = app.global::<OverlayTool>();
                    let rotation = number(&tool.get_rotation(), "rotation").unwrap_or_default();
                    tool.set_rotation(format_number((rotation + 90.0).rem_euclid(360.0)).into());
                }
            }
        });
        tool.on_preview({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    show_preview(&app.global::<OverlayTool>(), session, &state);
                });
            }
        });
        tool.on_apply({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    if tool.get_preview_due() {
                        tool.set_preview_due(false);
                        show_preview(&tool, session, &state);
                    }
                    let Some(token) = state.token.get() else {
                        return;
                    };
                    match session.apply_overlay(Actor::User, token) {
                        Ok(_) => {
                            forget_spot(&tool, &state);
                            tool.set_summary(
                                "Overlay added. Click a surface to place another.".into(),
                            );
                        }
                        Err(error) => tool.set_message(error.into()),
                    }
                });
            }
        });
        tool.on_cancel({
            let state = state.clone();
            move || {
                link.with(|app, session| {
                    let tool = app.global::<OverlayTool>();
                    drop_preview(&tool, session, &state);
                    forget_spot(&tool, &state);
                });
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            state,
        }
    }

    pub fn open(&self, session: &Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        forget_spot(&tool, &self.state);
        tool.set_summary("".into());
        show_material(&tool, session, &self.state);
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<OverlayTool>();
            use_material(&tool, session, &self.state, material);
            tool.set_preview_due(true);
        }
    }

    pub fn place(
        &self,
        session: &mut Session,
        camera: render::Camera,
        pointer: Pointer,
    ) -> Result<(), String> {
        let Some(app) = self.app.upgrade() else {
            return Ok(());
        };
        let tool = app.global::<OverlayTool>();
        let spot = session.overlay_spot(camera, pointer)?;
        self.state.spot.replace(Some(spot));
        tool.set_placed(true);
        show_preview(&tool, session, &self.state);
        Ok(())
    }

    pub fn refresh(&self, session: &Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<OverlayTool>();
        if self.state.spot.borrow().is_some()
            && !tool.get_preview_due()
            && tool.get_ready()
            && !session.owns_overlay(Actor::User, self.state.token.get())
        {
            tool.set_preview_due(true);
        }
    }
}
