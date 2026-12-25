use std::rc::Rc;

use map_core::surface::{Alignment, Justify, PaintMode, SurfaceEdit};
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::Side;

use crate::count::count;
use crate::docked_tool::{Link, PREVIEW_REMOVED, WAITS_TO_START};
use crate::face_edit_ui::{
    FaceDraft, Lost, lightmap_scale, number, shared_material, shared_number,
};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::ui::preview_image;
use crate::{AppWindow, TextureAction, TexturePaint, TextureTool};

pub struct Controller {
    app: slint::Weak<AppWindow>,
    draft: Rc<FaceDraft>,
}

fn show_material(tool: &TextureTool, session: &Session) {
    tool.set_material_image(
        session
            .material_preview(&tool.get_material())
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
}

fn show_sample(tool: &TextureTool, session: &Session) {
    let sample = session.surface_sample();
    let name = sample.map_or_else(String::new, |sample| sample.material.to_ascii_lowercase());
    if tool.get_sample() == name {
        return;
    }
    tool.set_sample_image(
        session
            .material_preview(&name)
            .ok()
            .map(|image| preview_image(&image))
            .unwrap_or_default(),
    );
    tool.set_sample(name.into());
}

fn load(tool: &TextureTool, session: &Session, draft: &FaceDraft) {
    let faces = draft.follow(session);
    let shared = |value: fn(&Side) -> f64| shared_number(&draft.sides(), value);
    tool.set_faces(faces.len() as i32);
    tool.set_material(shared_material(&draft.sides()).into());
    tool.set_shift_u(shared(|side| side.u_axis.offset));
    tool.set_shift_v(shared(|side| side.v_axis.offset));
    tool.set_scale_u(shared(|side| side.u_axis.scale));
    tool.set_scale_v(shared(|side| side.v_axis.scale));
    tool.set_rotation(shared(|side| side.rotation));
    tool.set_lightmap_scale(shared(|side| f64::from(side.lightmap_scale)));
    tool.set_u_x(shared(|side| side.u_axis.axis.x));
    tool.set_u_y(shared(|side| side.u_axis.axis.y));
    tool.set_u_z(shared(|side| side.u_axis.axis.z));
    tool.set_v_x(shared(|side| side.v_axis.axis.x));
    tool.set_v_y(shared(|side| side.v_axis.axis.y));
    tool.set_v_z(shared(|side| side.v_axis.axis.z));
    tool.set_axes_edited(false);
    tool.set_varying(false);
    tool.set_ready(false);
    tool.set_preview_due(false);
    show_material(tool, session);
    show_sample(tool, session);
}

/// The form shows rounded values. Only those that were changed count.
fn patch(tool: &TextureTool, sides: &[Side]) -> Result<SurfaceEdit, String> {
    let entered = |text: SharedString, value: fn(&Side) -> f64| {
        (text != shared_number(sides, value)).then_some(text)
    };
    let changed = |text: SharedString, value: fn(&Side) -> f64, name: &str| {
        entered(text, value).map_or(Ok(None), |text| number(&text, name))
    };
    let axis = |[x, y, z]: [Option<SharedString>; 3]| {
        let part = |text: Option<SharedString>| text.map_or(Ok(None), |text| number(&text, "axis"));
        let axis = [part(x)?, part(y)?, part(z)?];
        Ok::<_, String>((axis != [None; 3]).then_some(axis))
    };
    let material = tool.get_material();
    let is_new_material = material != shared_material(sides);
    let rotation = match tool.get_axes_edited() {
        true => None,
        false => changed(tool.get_rotation(), |side| side.rotation, "rotation")?,
    };
    Ok(SurfaceEdit {
        material: (is_new_material && !material.trim().is_empty())
            .then(|| material.trim().to_owned()),
        shift_u: changed(tool.get_shift_u(), |side| side.u_axis.offset, "offset")?,
        shift_v: changed(tool.get_shift_v(), |side| side.v_axis.offset, "offset")?,
        scale_u: changed(tool.get_scale_u(), |side| side.u_axis.scale, "scale")?,
        scale_v: changed(tool.get_scale_v(), |side| side.v_axis.scale, "scale")?,
        rotation,
        u_axis: axis([
            entered(tool.get_u_x(), |side| side.u_axis.axis.x),
            entered(tool.get_u_y(), |side| side.u_axis.axis.y),
            entered(tool.get_u_z(), |side| side.u_axis.axis.z),
        ])?,
        v_axis: axis([
            entered(tool.get_v_x(), |side| side.v_axis.axis.x),
            entered(tool.get_v_y(), |side| side.v_axis.axis.y),
            entered(tool.get_v_z(), |side| side.v_axis.axis.z),
        ])?,
        lightmap_scale: entered(tool.get_lightmap_scale(), |side| {
            f64::from(side.lightmap_scale)
        })
        .map_or(Ok(None), |text| lightmap_scale(&text))?,
        ..Default::default()
    })
}

fn follow_changed_faces(
    tool: &TextureTool,
    session: &Session,
    draft: &FaceDraft,
) -> Result<(), String> {
    let checked = draft.check(session);
    if checked.is_err() {
        load(tool, session, draft);
    }
    checked
}

fn show_waiting(tool: &TextureTool, waits: Option<&'static str>) {
    if waits.is_some() || tool.get_message() == WAITS_TO_START {
        tool.set_message(waits.unwrap_or_default().into());
    }
}

fn note_lost_preview(tool: &TextureTool, session: &Session, draft: &FaceDraft) {
    let Some(lost) = draft.lost_preview(session) else {
        return;
    };
    tool.set_ready(false);
    match lost {
        Lost::Closed => tool.set_preview_due(true),
        Lost::Replaced => tool.set_message(PREVIEW_REMOVED.into()),
    }
}

fn preview(tool: &TextureTool, session: &mut Session, draft: &FaceDraft) {
    tool.set_preview_due(false);
    if let Err(error) = follow_changed_faces(tool, session, draft) {
        tool.set_message(error.into());
        return;
    }
    let faces = session.selected_faces();
    if faces.is_empty() {
        return;
    }
    let patch = patch(tool, &draft.sides());
    let result = patch.and_then(|patch| {
        if tool.get_varying() {
            let limits = variation_limits(tool)?;
            session.preview_varied_faces(&faces, tool.get_shuffle() as u32, limits, &patch)
        } else {
            session.edit_faces(Actor::User, &faces, patch, false, true)
        }
    });
    match result {
        Ok(_) => {
            tool.set_ready(draft.remember(session));
            tool.set_message("".into());
            tool.set_summary("".into());
        }
        Err(error) => {
            draft.discard(session);
            tool.set_ready(false);
            tool.set_message(error.into());
        }
    }
}

fn commit(tool: &TextureTool, session: &mut Session, draft: &FaceDraft) -> Result<(), String> {
    follow_changed_faces(tool, session, draft)?;
    if tool.get_preview_due() {
        preview(tool, session, draft);
    }
    tool.set_ready(false);
    if let Some(changed) = draft.commit(session)? {
        load(tool, session, draft);
        tool.set_summary(format!("Changed {}", count(changed, "face", "faces")).into());
    }
    Ok(())
}

fn act(session: &mut Session, action: TextureAction, rotation: f64) -> Result<usize, String> {
    let mut patch = SurfaceEdit::default();
    let mut fit = false;
    match action {
        TextureAction::Left => patch.justify_u = Some((Justify::Start, 0)),
        TextureAction::Center => patch.justify_u = Some((Justify::Center, 0)),
        TextureAction::Right => patch.justify_u = Some((Justify::End, 0)),
        TextureAction::Top => patch.justify_v = Some((Justify::Start, 0)),
        TextureAction::Middle => patch.justify_v = Some((Justify::Center, 0)),
        TextureAction::Bottom => patch.justify_v = Some((Justify::End, 0)),
        TextureAction::Fit => fit = true,
        TextureAction::World | TextureAction::Face => {
            patch.alignment = Some(match action {
                TextureAction::World => Alignment::World,
                _ => Alignment::Face,
            });
            patch.rotation = Some(0.0);
        }
        TextureAction::Turn => patch.rotation = Some((rotation + 90.0).rem_euclid(360.0)),
    }
    let faces = session.selected_faces();
    session.edit_faces(Actor::User, &faces, patch, fit, false)
}

fn paint(session: &mut Session, paint: TexturePaint) -> Result<usize, String> {
    let faces = session.selected_faces();
    let mode = match paint {
        TexturePaint::Material => PaintMode::Material,
        TexturePaint::Placement => PaintMode::Projection,
        TexturePaint::Edge => PaintMode::Wrap,
        TexturePaint::Connected => {
            return session
                .propagate_face_texture(Actor::User, &faces, false)
                .map(|chain| chain.changed);
        }
    };
    session.paint_face_texture(Actor::User, &faces, mode, false)
}

fn variation_limits(tool: &TextureTool) -> Result<[f64; 2], String> {
    let limits = [
        number(&tool.get_vary_u(), "largest shift")?.unwrap_or_default(),
        number(&tool.get_vary_v(), "largest shift")?.unwrap_or_default(),
    ];
    if limits == [0.0; 2] {
        return Err("Enter how far the texture may shift.".into());
    }
    Ok(limits)
}

fn vary(tool: &TextureTool, session: &mut Session, draft: &FaceDraft) -> Result<(), String> {
    follow_changed_faces(tool, session, draft)?;
    if let Err(error) = variation_limits(tool) {
        draft.discard(session);
        tool.set_ready(false);
        return Err(error);
    }
    tool.set_varying(true);
    preview(tool, session, draft);
    Ok(())
}

fn report_change(tool: &TextureTool, result: Result<usize, String>) {
    match result {
        Ok(changed) => {
            tool.set_message("".into());
            tool.set_summary(format!("Changed {}", count(changed, "face", "faces")).into());
        }
        Err(error) => tool.set_message(error.into()),
    }
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let draft = Rc::new(FaceDraft::default());
        let tool = app.global::<TextureTool>();
        tool.on_material_changed({
            let link = link.clone();
            move || {
                link.with(|app, session| show_material(&app.global::<TextureTool>(), session));
            }
        });
        tool.on_act({
            let (link, draft) = (link.clone(), draft.clone());
            move |action| {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    let result = commit(&tool, session, &draft).and_then(|()| {
                        let rotation = shared_number(&draft.sides(), |side| side.rotation);
                        let rotation = number(&rotation, "rotation")?.unwrap_or_default();
                        act(session, action, rotation)
                    });
                    load(&tool, session, &draft);
                    report_change(&tool, result);
                });
            }
        });
        tool.on_sample_face({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    let result = commit(&tool, session, &draft).and_then(|()| {
                        let faces = session.selected_faces();
                        let [face] = faces.as_slice() else {
                            return Err("Click one face to sample it.".into());
                        };
                        session.sample_face_texture(*face)
                    });
                    show_sample(&tool, session);
                    match result {
                        Ok(()) => {
                            tool.set_message("".into());
                            tool.set_summary("Sampled. Now click the target faces.".into());
                        }
                        Err(error) => tool.set_message(error.into()),
                    }
                });
            }
        });
        tool.on_paint({
            let (link, draft) = (link.clone(), draft.clone());
            move |mode| {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    let result = commit(&tool, session, &draft).and_then(|()| paint(session, mode));
                    load(&tool, session, &draft);
                    report_change(&tool, result);
                });
            }
        });
        tool.on_vary({
            let (link, draft) = (link.clone(), draft.clone());
            move |shuffle| {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    if shuffle {
                        tool.set_shuffle(tool.get_shuffle().wrapping_add(1));
                    }
                    if let Err(error) = vary(&tool, session, &draft) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_preview({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                link.with(|app, session| {
                    preview(&app.global::<TextureTool>(), session, &draft);
                });
            }
        });
        tool.on_apply({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    if let Err(error) = commit(&tool, session, &draft) {
                        tool.set_message(error.into());
                    }
                });
            }
        });
        tool.on_cancel({
            let draft = draft.clone();
            move || {
                link.with(|_, session| draft.close(session));
                link.finish();
            }
        });
        Self {
            app: app.as_weak(),
            draft,
        }
    }

    pub fn open(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<TextureTool>();
        tool.set_message("".into());
        tool.set_summary("".into());
        self.draft.open(session);
        load(&tool, session, &self.draft);
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<TextureTool>();
        show_waiting(&tool, self.draft.continue_start(session));
        if self.draft.has_same_faces(session) {
            note_lost_preview(&tool, session, &self.draft);
            show_sample(&tool, session);
        } else {
            load(&tool, session, &self.draft);
        }
    }

    pub fn keep_changes(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<TextureTool>();
        if let Err(error) = commit(&tool, session, &self.draft) {
            tool.set_message(error.into());
        }
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<TextureTool>();
            tool.set_material(material.into());
            show_material(&tool, session);
            tool.set_preview_due(true);
        }
    }

    pub fn refresh_material(&self, session: &Session) {
        if let Some(app) = self.app.upgrade() {
            show_material(&app.global::<TextureTool>(), session);
        }
    }
}
