use std::rc::Rc;

use map_core::surface::{Alignment, Justify, PaintMode, SurfaceEdit};
use slint::{ComponentHandle, SharedString};
use source_formats::vmf::Side;

use crate::count::count;
use crate::docked_tool::{Link, optional_number as number};
use crate::face_edit_ui::{FaceDraft, lightmap_scale, shared_material, shared_number};
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Session};
use crate::ui::{due_preview, preview_image};
use crate::{AppWindow, DuePreview, TextureAction, TexturePaint, TextureTool};

#[derive(Clone)]
pub struct Controller {
    app: slint::Weak<AppWindow>,
    link: Link,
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
    tool.set_shuffle_error("".into());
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
        tool.set_message("".into());
    }
    checked
}

fn preview(
    tool: &TextureTool,
    session: &mut Session,
    draft: &FaceDraft,
    shuffle: bool,
) -> Result<(), String> {
    follow_changed_faces(tool, session, draft)?;
    let faces = session.selected_faces();
    if faces.is_empty() {
        tool.set_preview_due(false);
        return Ok(());
    }
    let vary = shuffle || tool.get_varying();
    let mut seed = tool.get_shuffle();
    if shuffle {
        seed = seed.wrapping_add(1);
    }
    let result = patch(tool, &draft.sides()).and_then(|patch| {
        if vary {
            let limits = variation_limits(tool)?;
            session.preview_varied_faces(&faces, seed as u32, limits, &patch)
        } else {
            session.edit_faces(Actor::User, &faces, patch, false, true)
        }
    });
    if shuffle
        && !tool.get_varying()
        && let Err(error) = result
    {
        return Err(error);
    }
    tool.set_preview_due(false);
    if !vary && !tool.get_shuffle_error().is_empty() {
        let limits = variation_limits(tool).and_then(Session::check_uv_shifts);
        tool.set_shuffle_error(limits.err().unwrap_or_default().into());
    }
    let result = draft.record_preview(session, result);
    tool.set_ready(result.is_ok());
    tool.set_summary("".into());
    result?;
    if shuffle {
        tool.set_shuffle(seed);
        tool.set_varying(true);
        tool.set_shuffle_error("".into());
    }
    tool.set_message("".into());
    Ok(())
}

fn commit(tool: &TextureTool, session: &mut Session, draft: &FaceDraft) -> Result<(), String> {
    if tool.get_preview_due() {
        preview(tool, session, draft, false)?;
    } else {
        follow_changed_faces(tool, session, draft)?;
    }
    tool.set_ready(false);
    if let Some(changed) = draft.commit(session)? {
        load(tool, session, draft);
        tool.set_summary(summary(changed).into());
    }
    Ok(())
}

fn act(session: &mut Session, action: TextureAction) -> Result<usize, String> {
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
        TextureAction::Turn => patch.rotation_delta = Some(90.0),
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

fn summary(changed: usize) -> String {
    format!("Changed {}", count(changed, "face", "faces"))
}

fn sample(session: &mut Session) -> Result<String, String> {
    let faces = session.selected_faces();
    let [face] = faces.as_slice() else {
        return Err("Click one face to sample it.".into());
    };
    session.sample_face_texture(*face)?;
    Ok("Sampled. Now click the target faces.".into())
}

impl Controller {
    fn after_commit(&self, action: impl FnOnce(&mut Session) -> Result<String, String>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<TextureTool>();
        let due = app.global::<DuePreview>();
        let pending = tool.get_preview_due() || due.get_follows();
        if pending && due.invoke_gives_way() || due.get_paused() {
            return;
        }
        self.link.with(|_, session| {
            match commit(&tool, session, &self.draft).and_then(|()| action(session)) {
                Ok(summary) => {
                    load(&tool, session, &self.draft);
                    tool.set_message("".into());
                    tool.set_summary(summary.into());
                }
                Err(error) => tool.set_message(error.into()),
            }
        });
        if pending {
            due.invoke_finished();
        }
    }

    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let draft = Rc::new(FaceDraft::default());
        let controller = Self {
            app: app.as_weak(),
            link: link.clone(),
            draft: draft.clone(),
        };
        let tool = app.global::<TextureTool>();
        tool.on_material_changed({
            let link = link.clone();
            move || {
                link.with(|app, session| show_material(&app.global::<TextureTool>(), session));
            }
        });
        tool.on_act({
            let controller = controller.clone();
            move |action| controller.after_commit(|session| act(session, action).map(summary))
        });
        tool.on_sample_face({
            let controller = controller.clone();
            move || controller.after_commit(sample)
        });
        tool.on_paint({
            let controller = controller.clone();
            move |mode| controller.after_commit(|session| paint(session, mode).map(summary))
        });
        tool.on_vary({
            let (link, draft) = (link.clone(), draft.clone());
            move |shuffle| {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    if let Err(error) = preview(&tool, session, &draft, shuffle) {
                        if tool.get_varying() {
                            tool.set_message(error.into());
                        } else {
                            tool.set_shuffle_error(error.into());
                        }
                    }
                });
            }
        });
        tool.on_preview({
            let (link, draft) = (link.clone(), draft.clone());
            move || {
                link.with(|app, session| {
                    let tool = app.global::<TextureTool>();
                    if let Err(error) = preview(&tool, session, &draft, false) {
                        tool.set_message(error.into());
                    }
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
        tool.on_cancel(move || {
            link.with(|_, session| draft.close(session));
            link.finish();
        });
        controller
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
        if due_preview::needs_face_reload(&app, session, &self.draft) {
            load(&tool, session, &self.draft);
        } else {
            show_sample(&tool, session);
        }
    }

    pub fn has_changes(&self) -> bool {
        self.draft.has_changes()
    }

    pub fn keep_changes(&self, app: &AppWindow, session: &mut Session) -> Result<(), String> {
        commit(&app.global::<TextureTool>(), session, &self.draft)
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
