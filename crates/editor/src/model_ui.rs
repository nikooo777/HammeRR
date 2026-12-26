use std::cell::{Cell, RefCell};
use std::rc::Rc;

use map_core::ObjectId;
use slint::{ComponentHandle, Model as _};

use crate::{
    ModelWindow,
    runtime::{DocumentAccess, DocumentContinuation},
    session::{Actor, Session, model_parenting::Mode},
};

pub struct Controller {
    pub window: ModelWindow,
    target: Rc<Cell<Option<(u32, u64)>>>,
    guide: Rc<Cell<Option<u64>>>,
    attachment_edit: Rc<RefCell<Option<AttachmentEdit>>>,
}

#[derive(PartialEq, Eq)]
struct AttachmentEdit {
    parent: u32,
    child: u32,
    revision: u64,
    scene: u64,
    attachment: String,
    parent_name: Option<String>,
}

fn attachment_target(session: &Session, target: Option<(u32, u64)>) -> Result<u32, String> {
    let (id, generation) = target.ok_or("Select a model entity")?;
    if generation != session.document_generation() {
        return Err("Map changed; reopen model details".into());
    }
    Ok(id)
}

fn attachment_index(window: &ModelWindow) -> Option<usize> {
    usize::try_from(window.get_attachment_index())
        .ok()
        .filter(|&index| index > 0 && index < window.get_attachments().row_count())
}

fn refresh_attachment(window: &ModelWindow, report: &serde_json::Value, model_changed: bool) {
    let attachments = report["attachments"].as_array().unwrap();
    let previous = window.get_attachments();
    let names = std::iter::once("Choose an attachment…".into())
        .chain(
            attachments
                .iter()
                .map(|attachment| attachment["name"].as_str().unwrap().into()),
        )
        .collect::<Vec<slint::SharedString>>();
    if model_changed || !previous.iter().eq(names.iter().cloned()) {
        let index = if model_changed {
            None
        } else {
            attachment_index(window)
                .and_then(|index| previous.row_data(index))
                .and_then(|name| {
                    names
                        .iter()
                        .enumerate()
                        .skip(1)
                        .find(|(_, candidate)| *candidate == &name)
                })
                .map(|(index, _)| index)
        };
        window.set_attachments(slint::ModelRc::new(slint::VecModel::from(names)));
        window.set_attachment_index(index.map_or(0, |index| index as i32));
        if index.is_none() {
            window.set_show_axes(false);
            window.set_attachment_result("".into());
        }
    }
    window.set_attachment_info(
        attachment_index(window)
            .and_then(|index| attachments.get(index - 1))
            .map(|attachment| {
                let point = &attachment["position"];
                format!(
                    "Displayed position · X {:.2} · Y {:.2} · Z {:.2}\nBone {}{}",
                    point[0].as_f64().unwrap(),
                    point[1].as_f64().unwrap(),
                    point[2].as_f64().unwrap(),
                    attachment["bone"],
                    if attachment["world_aligned"] == true {
                        " · world-aligned axes"
                    } else {
                        ""
                    }
                )
            })
            .unwrap_or_default()
            .into(),
    );
}

fn attachment_edit(
    window: &ModelWindow,
    session: &Session,
    pinned: Option<(u32, u64)>,
) -> Result<AttachmentEdit, String> {
    let parent = attachment_target(session, pinned)?;
    if !std::ptr::eq(session.render_document(), session.document()) {
        return Err("Finish the active geometry preview before using an attachment".into());
    }
    if session.face_mode() || session.component_picking().is_some() {
        return Err("Switch to Objects mode and select one other point entity".into());
    }
    let [ObjectId::Entity(child)] = session.selected_ids()[..] else {
        return Err("Select one other point entity in the viewport or Outliner".into());
    };
    if child == parent {
        return Err("Select one other point entity in the viewport or Outliner".into());
    }
    let parent_entity = session
        .document()
        .entity(parent)
        .ok_or("The model entity was removed")?;
    let child_entity = session
        .document()
        .entity(child)
        .ok_or("The selected entity was removed")?;
    crate::session::model_parenting::check_pair(parent_entity, child_entity)?;
    let attachments = window.get_attachments();
    let attachment = attachment_index(window)
        .and_then(|index| attachments.row_data(index))
        .ok_or("Choose an attachment")?;
    if attachments
        .iter()
        .skip(1)
        .filter(|name| name.as_str().eq_ignore_ascii_case(attachment.as_str()))
        .take(2)
        .count()
        != 1
    {
        return Err("This attachment name is ambiguous".into());
    }
    let parent_name = parent_entity
        .properties
        .unique("targetname")?
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned);
    Ok(AttachmentEdit {
        parent,
        child,
        revision: session.document().revision(),
        scene: session.edited_scene_serial(),
        attachment: attachment.to_string(),
        parent_name,
    })
}

fn refresh_attachment_edit(
    window: &ModelWindow,
    session: &Session,
    pinned: Option<(u32, u64)>,
    shown: &RefCell<Option<AttachmentEdit>>,
) {
    let child = attachment_edit(window, session, pinned);
    window.set_child_ready(child.is_ok());
    match &child {
        Ok(edit) => {
            let entity = session
                .document()
                .entity(edit.child)
                .expect("attachment child");
            let class = entity.classname().unwrap_or("Point entity");
            let name = entity.properties.get("targetname").unwrap_or_default();
            let label = if name.is_empty() {
                format!("entity:{} · {class}", edit.child)
            } else {
                format!("entity:{} · {class} · {name}", edit.child)
            };
            window.set_child_label(label.into());
            window.set_parent_link(
                edit.parent_name
                    .as_ref()
                    .map(|name| format!("{name},{}", edit.attachment))
                    .unwrap_or_default()
                    .into(),
            );
        }
        Err(error) => {
            window.set_child_label(error.as_str().into());
            window.set_parent_link("".into());
        }
    }
    *shown.borrow_mut() = child.ok();
}

fn apply_attachment(
    window: &ModelWindow,
    session: &mut Session,
    pinned: Option<(u32, u64)>,
    shown: &RefCell<Option<AttachmentEdit>>,
) -> Result<String, String> {
    if !window.window().is_visible() {
        return Err("Reopen Model details to use an attachment".into());
    }
    let current = attachment_edit(window, session, pinned)?;
    if shown.borrow().as_ref() != Some(&current) {
        return Err(
            "The map, model or selection changed. Review the child and attachment again.".into(),
        );
    }
    let action = window.get_attachment_mode();
    let mode = match action {
        0 if current.parent_name.is_some() => Mode::Parent,
        1 => Mode::Place,
        2 if current.parent_name.is_some() => Mode::PlaceAndParent,
        0 | 2 => return Err("The model needs a named dynamic prop to parent a child".into()),
        _ => return Err("Choose an attachment action".into()),
    };
    let outcome = session.attach_to_model(
        Actor::User,
        current.parent,
        current.child,
        &current.attachment,
        mode,
    )?;
    let mut summary = format!("entity:{}", current.child);
    if mode.places() {
        let [x, y, z] = outcome.origin;
        summary.push_str(&format!(" placed at {x:.2}, {y:.2}, {z:.2}"));
    }
    if mode.binds()
        && let Some(parent) = outcome.parentname
    {
        summary.push_str(&format!(
            "{}parented to {parent}",
            if mode.places() { " and " } else { " " }
        ));
    }
    Ok(summary)
}

fn show_attachment(
    window: &ModelWindow,
    session: &mut Session,
    target: Option<(u32, u64)>,
    guide: &Cell<Option<u64>>,
) {
    if !window.get_show_axes() {
        if let Some(token) = guide.take() {
            let _ = session.clear_model_attachment(token);
        }
        return;
    }
    let result = attachment_target(session, target).and_then(|id| {
        let index = attachment_index(window).ok_or("Choose an attachment")?;
        session.show_model_attachment(id, index)
    });
    match result {
        Ok(report) => guide.set(report["token"].as_u64()),
        Err(error) => {
            if let Some(token) = guide.take() {
                let _ = session.clear_model_attachment(token);
            }
            window.set_show_axes(false);
            window.set_message(error.into());
        }
    }
}

fn refresh(window: &ModelWindow, session: &Session, target: Option<(u32, u64)>) {
    let result = attachment_target(session, target).and_then(|id| session.inspect_entity_model(id));
    match result {
        Ok(report) => {
            let asset = &report["asset"];
            let path = asset["path"].as_str().unwrap_or_default();
            let model_changed = window.get_attachments().row_count() > 1
                && window.get_model_path().as_str() != path;
            refresh_attachment(window, &report, model_changed);
            window.set_parent_label(
                target
                    .and_then(|(id, _)| {
                        session.render_document().entity(id).map(|entity| {
                            let name = entity.properties.get("targetname").unwrap_or_default();
                            if name.is_empty() {
                                format!("entity:{id}")
                            } else {
                                format!("entity:{id} · {name}")
                            }
                        })
                    })
                    .unwrap_or_default()
                    .into(),
            );
            let animation = session.model_animation();
            window.set_pose_info(
                if let (Some((id, _)), Some(sequence), Some(seconds)) = (
                    target,
                    animation["sequence"].as_str(),
                    animation["seconds"].as_f64(),
                ) && animation["entity"] == id
                    && animation["state"] != "stale"
                {
                    format!(
                        "Pose at {seconds:.3} s · {sequence} · body {} · LOD 0",
                        asset["body"]
                    )
                    .into()
                } else if asset["pose"] == "reference" {
                    format!(
                        "Reference pose · {} bones · body {} · LOD 0.",
                        asset["reference_bones"], asset["body"]
                    )
                    .into()
                } else {
                    format!("Static model · body {} · LOD 0.", asset["body"]).into()
                },
            );
            window.set_bodygroups(slint::ModelRc::new(slint::VecModel::from(
                asset["bodygroups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|group| group["variants"].as_array().unwrap().len() > 1)
                    .map(|group| {
                        format!(
                                    "{} · {}",
                                    group["label"].as_str().unwrap(),
                                    group["variants"][group["selected"].as_u64().unwrap() as usize]
                                        ["label"]
                                        .as_str()
                                        .unwrap()
                                )
                        .into()
                    })
                    .collect::<Vec<slint::SharedString>>(),
            )));
            window.set_model_path(path.into());
            window.set_geometry(
                format!(
                    "Geometry · {} vertices · {} triangles · meshes: {}",
                    asset["vertices"], asset["triangles"], asset["meshes"]
                )
                .into(),
            );
            let mut skin_info = format!(
                "Skin {} · {} available · body parts: {}",
                asset["skin"].as_u64().unwrap_or(0),
                asset["skins"],
                asset["body_parts"]
            );
            if let Some(scale) = report["model_scale"]["effective"].as_f64() {
                skin_info.push_str(&format!("\nModel scale {scale} · about entity origin"));
            }
            if report["opacity_preview"] == true
                && let Some(label) = report["appearance"]["mode_label"].as_str()
            {
                skin_info.push_str(&format!(
                    "\n{label} · Preview blend {}/255",
                    report["appearance"]["fx_blend"]
                ));
            }
            window.set_skin_info(skin_info.into());
            let bounds = report["world_bounds"]
                .as_array()
                .map(|bounds| {
                    let point = |index: usize, axis: usize| {
                        bounds[index][axis].as_f64().unwrap_or_default()
                    };
                    format!(
                        "World bounds · X {:.2} to {:.2} · Y {:.2} to {:.2} · Z {:.2} to {:.2}",
                        point(0, 0),
                        point(1, 0),
                        point(0, 1),
                        point(1, 1),
                        point(0, 2),
                        point(1, 2)
                    )
                })
                .unwrap_or_default();
            window.set_bounds(bounds.into());
            window.set_materials(
                Rc::new(slint::VecModel::from(
                    asset["materials"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|value| value.as_str().map(Into::into))
                        .collect::<Vec<slint::SharedString>>(),
                ))
                .into(),
            );
            window.set_message(if let Some(error) = report["error"].as_str() {
                error.into()
            } else if let Some(error) = report["attachment_error"].as_str() {
                error.into()
            } else if report["hidden"].as_bool() == Some(true) {
                "This entity is hidden.".into()
            } else if report["helper"] == true {
                "Selected bodygroups have no mesh; an editor helper is shown.".into()
            } else {
                "".into()
            });
        }
        Err(error) => {
            window.set_attachments(Default::default());
            window.set_attachment_index(0);
            window.set_parent_label("".into());
            window.set_attachment_info("".into());
            window.set_geometry("Model preview unavailable".into());
            window.set_skin_info("".into());
            window.set_bounds("".into());
            window.set_pose_info("".into());
            window.set_bodygroups(Default::default());
            window.set_materials(Default::default());
            window.set_message(error.into());
        }
    }
}

fn callback(
    window: &slint::Weak<ModelWindow>,
    continuation: &DocumentContinuation,
    body: impl FnOnce(ModelWindow, &mut Session),
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = continuation.upgrade().and_then(|access| {
        access.with_session(|session| {
            body(window.clone_strong(), session);
            Ok(())
        })
    });
    if let Err(error) = result {
        window.set_message(error.into());
    }
}

impl Controller {
    pub fn new_with_access(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let continuation = access.downgrade();
        let window = ModelWindow::new()?;
        let target = Rc::new(Cell::new(None));
        let guide = Rc::new(Cell::new(None::<u64>));
        let attachment_edit = Rc::new(RefCell::new(None));
        window.on_attachment_changed({
            let (window, continuation, target, guide, shown) = (
                window.as_weak(),
                continuation.clone(),
                target.clone(),
                guide.clone(),
                attachment_edit.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    window.set_attachment_result("".into());
                    refresh(&window, session, target.get());
                    show_attachment(&window, session, target.get(), &guide);
                    refresh_attachment_edit(&window, session, target.get(), &shown);
                })
            }
        });
        window.on_show_attachment({
            let (window, continuation, target, guide, shown) = (
                window.as_weak(),
                continuation.clone(),
                target.clone(),
                guide.clone(),
                attachment_edit.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    refresh(&window, session, target.get());
                    show_attachment(&window, session, target.get(), &guide);
                    refresh_attachment_edit(&window, session, target.get(), &shown);
                })
            }
        });
        window.on_apply_attachment({
            let (window, continuation, target, shown) = (
                window.as_weak(),
                continuation.clone(),
                target.clone(),
                attachment_edit.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    let result = apply_attachment(&window, session, target.get(), &shown);
                    refresh(&window, session, target.get());
                    refresh_attachment_edit(&window, session, target.get(), &shown);
                    match result {
                        Ok(message) => {
                            window.set_attachment_failed(false);
                            window.set_attachment_result(message.into());
                        }
                        Err(error) => {
                            window.set_attachment_failed(true);
                            window.set_attachment_result(error.into());
                        }
                    }
                })
            }
        });
        window.on_frame_attachment({
            let (window, continuation, target, shown) = (
                window.as_weak(),
                continuation.clone(),
                target.clone(),
                attachment_edit.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    refresh(&window, session, target.get());
                    let result = attachment_target(session, target.get()).and_then(|id| {
                        let index = attachment_index(&window).ok_or("Choose an attachment")?;
                        session.frame_model_attachment(Actor::User, id, index, window.get_aspect())
                    });
                    if let Err(error) = result {
                        window.set_message(error.into());
                    }
                    refresh_attachment_edit(&window, session, target.get(), &shown);
                })
            }
        });
        window.on_reload({
            let (window, continuation, target, shown) = (
                window.as_weak(),
                continuation.clone(),
                target.clone(),
                attachment_edit.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    let snap_preview_cancelled = session.refresh_model_assets(Actor::User);
                    window.set_attachment_index(0);
                    window.set_show_axes(false);
                    window.set_attachment_result("".into());
                    refresh(&window, session, target.get());
                    refresh_attachment_edit(&window, session, target.get(), &shown);
                    if snap_preview_cancelled {
                        window.set_message(
                            "Model assets reloaded; preview snap to grid again".into(),
                        );
                    }
                })
            }
        });
        window.on_cancel({
            let (window, continuation, guide, target, shown) = (
                window.as_weak(),
                continuation.clone(),
                guide.clone(),
                target.clone(),
                attachment_edit.clone(),
            );
            move || {
                let Some(local_window) = window.upgrade() else {
                    return;
                };
                target.set(None);
                shown.borrow_mut().take();
                let token = guide.take();
                callback(&window, &continuation, |_, session| {
                    if let Some(token) = token {
                        let _ = session.clear_model_attachment(token);
                    }
                });
                local_window.set_show_axes(false);
                let _ = local_window.hide();
            }
        });
        window.window().on_close_requested({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    window.invoke_cancel();
                }
                slint::CloseRequestResponse::HideWindow
            }
        });
        Ok(Self {
            window,
            target,
            guide,
            attachment_edit,
        })
    }

    pub fn initialize(&self, session: &mut Session, id: u32) {
        if let Some(token) = self.guide.take() {
            let _ = session.clear_model_attachment(token);
        }
        self.window.set_show_axes(false);
        self.window.set_attachments(Default::default());
        self.window.set_attachment_index(0);
        self.window.set_attachment_mode(0);
        self.window.set_attachment_result("".into());
        self.target.set(Some((id, session.document_generation())));
        self.window.set_model_path(
            session
                .render_document()
                .entity(id)
                .and_then(|entity| entity.properties.get("model"))
                .unwrap_or("Model details")
                .into(),
        );
        self.refresh(session);
    }

    pub fn refresh(&self, session: &Session) {
        refresh(&self.window, session, self.target.get());
        refresh_attachment_edit(
            &self.window,
            session,
            self.target.get(),
            &self.attachment_edit,
        );
        if let Some(token) = self.guide.get() {
            let report = session.model_attachment_guide();
            if report["token"] != token {
                self.guide.set(None);
                self.window.set_show_axes(false);
            } else if report["valid"] != true {
                self.window.set_show_axes(false);
            }
        }
    }
}
