use std::cell::{Cell, RefCell};
use std::rc::Rc;

use slint::{ComponentHandle, Model};

use crate::{
    AssetTile, ModelBodygroupRow, ModelBrowserWindow,
    asset_catalog::{self, ALL, PAGE_SIZE},
    asset_panel_ui::path_tile,
    asset_pictures::{ModelPictures, draw_tiles, forget_outdated, shorten_names},
    model_preview::PreviewRenderer,
    runtime::{DocumentAccess, DocumentContinuation},
    session::{Actor, Session},
};
use editor_core::session::outside_changes::CHANGED_JUST_NOW;

type PickModel = Box<dyn Fn(&str, i32, i32)>;

pub struct Controller {
    pub window: ModelBrowserWindow,
    token: Rc<Cell<Option<u64>>>,
    sources: Rc<RefCell<Vec<String>>>,
    preview: Rc<RefCell<Preview>>,
    picked: Rc<RefCell<Option<PickModel>>>,
    pictures: Rc<RefCell<ModelPictures>>,
}

fn mesh_count(count: u64) -> String {
    match count {
        1 => "1 mesh".to_owned(),
        count => format!("{count} meshes"),
    }
}

fn load_catalog(
    window: &ModelBrowserWindow,
    session: &mut Session,
    sources: &mut Vec<String>,
    start: usize,
) {
    let group = window.get_group().to_string();
    let source = sources
        .get(window.get_source_index() as usize)
        .map_or(ALL, String::as_str)
        .to_owned();
    let report = match session.browse_models_filtered(
        &window.get_query(),
        &group,
        start,
        PAGE_SIZE,
        Some(&source),
    ) {
        Ok(report) => report,
        Err(error) => {
            window.set_rows(Default::default());
            window.set_total(0);
            window.set_catalog_label("The model list is unavailable".into());
            window.set_message(error.into());
            return;
        }
    };
    window.set_groups(asset_catalog::report_group_rows(&report));
    let mut source_labels = vec![
        "All sources".into(),
        "Directories".into(),
        "VPK archives".into(),
        "Unavailable".into(),
    ];
    *sources = [ALL, "directory", "vpk", "unavailable"]
        .map(str::to_owned)
        .to_vec();
    for row in report["sources"].as_array().unwrap() {
        sources.push(row["id"].as_str().unwrap().into());
        source_labels.push(
            format!(
                "{} · {}",
                row["kind"].as_str().unwrap(),
                row["mount"].as_str().unwrap()
            )
            .into(),
        );
    }
    window.set_source_labels(slint::ModelRc::new(slint::VecModel::from(source_labels)));
    window.set_source_index(
        sources
            .iter()
            .position(|candidate| candidate == &source)
            .unwrap_or(0) as i32,
    );
    if !asset_catalog::has_group(&report, &group) {
        window.set_group(ALL.into());
        load_catalog(window, session, sources, 0);
        return;
    }
    let mut rows = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| path_tile(row["path"].as_str().unwrap(), "models/", ".mdl"))
        .collect::<Vec<AssetTile>>();
    shorten_names(&mut rows);
    window.set_rows(asset_catalog::extend_rows(window.get_rows(), start, rows));
    window.set_pictures_due(true);
    let total = asset_catalog::total(&report);
    window.set_total(total as i32);
    window.set_catalog_label(asset_catalog::count_label(total, "model", "models"));
}

type PreviewKey = (u64, String, usize, u32, u64);

#[derive(Default)]
struct Preview {
    renderer: PreviewRenderer,
    seen: Option<PreviewKey>,
    failed: Option<(PreviewKey, String)>,
    dirty: bool,
}

fn choice_key(report: &serde_json::Value, generation: u64) -> Option<PreviewKey> {
    let asset = &report["asset"];
    (!asset.is_null()).then(|| {
        (
            report["token"].as_u64().unwrap(),
            asset["path"].as_str().unwrap().to_owned(),
            asset["skin"].as_u64().unwrap() as usize,
            asset["body"].as_u64().unwrap() as u32,
            generation,
        )
    })
}

fn present_targets(window: &ModelBrowserWindow, report: &serde_json::Value) {
    let count = report["count"].as_u64().unwrap();
    if count == 0 {
        window.set_source_summary("For the entity you place next".into());
        window.set_source_mixed(false);
        return;
    }
    let source = &report["source_fields"][0];
    let fields = [("path", "Model"), ("skin", "Skin"), ("body", "Body")]
        .into_iter()
        .map(|(key, label)| {
            let value = if report["mixed"][key] == true {
                "mixed".to_owned()
            } else if key == "path" {
                source[key]
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .unwrap_or("empty")
                    .to_owned()
            } else {
                source[key].to_string()
            };
            format!("{label}: {value}")
        })
        .collect::<Vec<_>>()
        .join(" · ");
    window.set_source_summary(
        format!(
            "{count} {} · {fields}",
            if count == 1 { "entity" } else { "entities" }
        )
        .into(),
    );
    window.set_source_mixed(
        ["path", "skin", "body"]
            .iter()
            .any(|key| report["mixed"][*key] == true),
    );
}

fn present(
    window: &ModelBrowserWindow,
    session: &Session,
    report: &serde_json::Value,
    preview: &mut Preview,
) {
    window.set_can_apply(false);
    present_targets(window, report);
    let asset = &report["asset"];
    if asset.is_null() {
        window.set_has_preview(false);
        preview.seen = None;
        return;
    }
    let path = asset["path"].as_str().unwrap();
    let skin = asset["skin"].as_u64().unwrap() as usize;
    let body = asset["body"].as_u64().unwrap() as u32;
    let key = (
        report["token"].as_u64().unwrap(),
        path.to_owned(),
        skin,
        body,
        session.materials().generation(),
    );
    window.set_path(path.into());
    window.set_skin_count(asset["skins"].as_u64().unwrap() as i32);
    window.set_skin(skin as i32);
    window.set_body(body as i32);
    let rows = asset["bodygroups"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|group| group["variants"].as_array().unwrap().len() > 1)
        .map(|group| ModelBodygroupRow {
            index: group["index"].as_u64().unwrap() as i32,
            label: group["label"].as_str().unwrap().into(),
            choices: slint::ModelRc::new(slint::VecModel::from(
                group["variants"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|variant| variant["label"].as_str().unwrap().into())
                    .collect::<Vec<slint::SharedString>>(),
            )),
            selected: group["selected"].as_u64().unwrap() as i32,
        })
        .collect::<Vec<_>>();
    window.set_bodygroups(slint::ModelRc::new(slint::VecModel::from(rows)));
    window.set_geometry(if asset["blank"] == true {
        "No visible geometry".into()
    } else {
        format!(
            "{} triangles · {} vertices · {}",
            asset["triangles"],
            asset["vertices"],
            mesh_count(asset["meshes"].as_u64().unwrap_or_default())
        )
        .into()
    });
    window.set_dimensions(if asset["blank"] == true {
        "This body is empty".into()
    } else {
        let low = &asset["local_bounds"][0];
        let high = &asset["local_bounds"][1];
        format!(
            "{:.0} × {:.0} × {:.0} units",
            high[0].as_f64().unwrap() - low[0].as_f64().unwrap(),
            high[1].as_f64().unwrap() - low[1].as_f64().unwrap(),
            high[2].as_f64().unwrap() - low[2].as_f64().unwrap()
        )
        .into()
    });
    window.set_materials(
        asset["materials"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join("\n")
            .into(),
    );
    window.set_material_count(asset["materials"].as_array().unwrap().len() as i32);
    window.set_provenance(asset["sources"].as_array().map_or_else(
        || "The source files are unknown".into(),
        |sources| {
            sources
                .iter()
                .map(|source| {
                    format!(
                        "{}: {} · {}",
                        source["path"].as_str().unwrap(),
                        source["source"]["kind"].as_str().unwrap(),
                        source["source"]["mount"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
                .into()
        },
    ));
    if let Some((failed, error)) = &preview.failed
        && failed == &key
    {
        window.set_has_preview(false);
        window.set_message(error.clone().into());
        return;
    }
    if preview.seen.as_ref() != Some(&key) {
        window.set_has_preview(false);
        preview.seen = None;
        match preview.renderer.render(session, path, skin, body, 640, 400) {
            Ok(pixels) => {
                window.set_preview(slint::Image::from_rgba8(slint::SharedPixelBuffer::<
                    slint::Rgba8Pixel,
                >::clone_from_slice(
                    &pixels, 640, 400
                )));
                preview.seen = Some(key);
                preview.failed = None;
            }
            Err(error) => {
                preview.failed = Some((key, error.clone()));
                window.set_message(error.into());
                return;
            }
        }
    }
    preview.dirty = false;
    window.set_has_preview(true);
    window.set_can_apply(true);
    window.set_message(
        asset["material_error"]
            .as_str()
            .map(|error| format!("The materials are unavailable: {error}"))
            .unwrap_or_default()
            .into(),
    );
    window.set_hint("The viewport previews your choice".into());
}

fn preview(
    window: &ModelBrowserWindow,
    session: &mut Session,
    token: Option<u64>,
    state: &mut Preview,
) {
    state.dirty = true;
    state.seen = None;
    state.failed = None;
    window.set_can_apply(false);
    window.set_has_preview(false);
    let result = token
        .ok_or("Reopen the model browser".to_owned())
        .and_then(|token| {
            session.choose_model_body(
                token,
                &window.get_path(),
                window.get_skin().max(0) as usize,
                window.get_body().max(0) as u32,
            )
        });
    match result {
        Ok(report) => present(window, session, &report, state),
        Err(error) => {
            window.set_can_apply(false);
            window.set_has_preview(false);
            window.set_geometry("".into());
            window.set_dimensions("".into());
            window.set_provenance("".into());
            window.set_materials("".into());
            window.set_material_count(0);
            window.set_bodygroups(Default::default());
            window.set_message(error.into());
        }
    }
}

fn callback(
    window: &slint::Weak<ModelBrowserWindow>,
    continuation: &DocumentContinuation,
    body: impl FnOnce(ModelBrowserWindow, &mut Session),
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
        let window = ModelBrowserWindow::new()?;
        let token = Rc::new(Cell::new(None));
        let sources = Rc::new(RefCell::new(Vec::new()));
        let renderer = Rc::new(RefCell::new(Preview::default()));
        let picked = Rc::new(RefCell::new(None::<PickModel>));
        let pictures = Rc::new(RefCell::new(ModelPictures::default()));
        window.on_draw_pictures({
            let (window, continuation) = (window.as_weak(), continuation.clone());
            let pictures = pictures.clone();
            move |first, count| {
                callback(&window, &continuation, |window, session| {
                    let rows = window.get_rows();
                    forget_outdated(&pictures.borrow(), session, &rows);
                    let finished = draw_tiles(&rows, first, count, |path| {
                        pictures.borrow_mut().picture(session, path).map(Some)
                    });
                    window.set_pictures_due(!finished);
                })
            }
        });
        window.on_search({
            let (window, continuation, sources) =
                (window.as_weak(), continuation.clone(), sources.clone());
            move || {
                callback(&window, &continuation, |window, session| {
                    load_catalog(&window, session, &mut sources.borrow_mut(), 0);
                })
            }
        });
        window.on_load_more({
            let (window, continuation, sources) =
                (window.as_weak(), continuation.clone(), sources.clone());
            move || {
                callback(&window, &continuation, |window, session| {
                    let start = window.get_rows().row_count();
                    load_catalog(&window, session, &mut sources.borrow_mut(), start);
                })
            }
        });
        window.on_preview_model({
            let (window, continuation, token, renderer) = (
                window.as_weak(),
                continuation.clone(),
                token.clone(),
                renderer.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    preview(&window, session, token.get(), &mut renderer.borrow_mut())
                })
            }
        });
        window.on_bodygroup_changed({
            let (window, continuation, token, renderer) = (
                window.as_weak(),
                continuation.clone(),
                token.clone(),
                renderer.clone(),
            );
            move |group, variant| {
                callback(&window, &continuation, |window, session| {
                    if renderer.borrow().dirty {
                        window.set_can_apply(false);
                        window.set_message(
                            "Preview the model path before changing bodygroups.".into(),
                        );
                        return;
                    }
                    let result = token
                        .get()
                        .ok_or("Reopen the model browser".to_owned())
                        .and_then(|token| {
                            session.choose_model_bodygroup(
                                token,
                                group.max(0) as usize,
                                variant.max(0) as usize,
                            )
                        });
                    match result {
                        Ok(report) => {
                            present(&window, session, &report, &mut renderer.borrow_mut())
                        }
                        Err(error) => {
                            window.set_can_apply(false);
                            if let Some(token) = token.get()
                                && let Ok(report) = session.model_choice(token)
                            {
                                present(&window, session, &report, &mut renderer.borrow_mut());
                            }
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.on_choose({
            let (window, continuation, token, renderer) = (
                window.as_weak(),
                continuation.clone(),
                token.clone(),
                renderer.clone(),
            );
            move |path| {
                callback(&window, &continuation, |window, session| {
                    window.set_path(path);
                    window.set_skin(0);
                    window.set_body(0);
                    preview(&window, session, token.get(), &mut renderer.borrow_mut());
                })
            }
        });
        window.on_invalidate({
            let (window, renderer) = (window.as_weak(), renderer.clone());
            move || {
                if let Some(window) = window.upgrade() {
                    let mut preview = renderer.borrow_mut();
                    preview.dirty = true;
                    preview.seen = None;
                    preview.failed = None;
                    window.set_can_apply(false);
                    window.set_has_preview(false);
                    window.set_geometry("".into());
                    window.set_dimensions("".into());
                    window.set_provenance("".into());
                    window.set_materials("".into());
                    window.set_material_count(0);
                    window.set_bodygroups(Default::default());
                    window.set_message("Press Preview to check this path.".into());
                }
            }
        });
        window.on_cancel({
            let (window, continuation, token) =
                (window.as_weak(), continuation.clone(), token.clone());
            move || {
                let Some(local_window) = window.upgrade() else {
                    return;
                };
                let result = continuation.upgrade().and_then(|access| {
                    access.with_session(|session| {
                        if let Some(current) = token.get() {
                            session.cancel_model_choice(current)?;
                            token.set(None);
                        }
                        local_window.hide().map_err(|error| {
                            format!("The model choice is closed, but the window could not be hidden: {error}")
                        })
                    })
                });
                if let Err(error) = result {
                    local_window.set_can_apply(false);
                    local_window.set_message(error.into());
                }
            }
        });
        window.on_apply({
            let (window, continuation, token, renderer, picked) = (
                window.as_weak(),
                continuation.clone(),
                token.clone(),
                renderer.clone(),
                picked.clone(),
            );
            move || {
                callback(&window, &continuation, |window, session| {
                    if renderer.borrow().dirty {
                        window.set_can_apply(false);
                        window.set_message("Preview the model path before Use model.".into());
                        return;
                    }
                    let result = token
                        .get()
                        .ok_or("Reopen the model browser".to_owned())
                        .and_then(|token| {
                            let report = session.model_choice(token)?;
                            if renderer.borrow().seen.as_ref()
                                != choice_key(&report, session.materials().generation()).as_ref()
                            {
                                present(&window, session, &report, &mut renderer.borrow_mut());
                                return Ok(None);
                            }
                            if let Some(pick) = picked.borrow().as_ref() {
                                session.cancel_model_choice(token)?;
                                pick(&window.get_path(), window.get_skin(), window.get_body());
                                return Ok(Some(report));
                            }
                            session.apply_model_choice(Actor::User, token).map(Some)
                        });
                    match result {
                        Ok(Some(_)) => {
                            token.set(None);
                            let _ = window.hide();
                        }
                        Ok(None) if window.get_can_apply() => window.set_message(
                            "Model choice changed. Review the preview before Use model.".into(),
                        ),
                        Ok(None) => (),
                        Err(error) => {
                            window.set_can_apply(error == CHANGED_JUST_NOW);
                            window.set_message(error.into());
                        }
                    }
                })
            }
        });
        window.window().on_close_requested({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    window.invoke_cancel();
                }
                slint::CloseRequestResponse::KeepWindowShown
            }
        });
        Ok(Self {
            window,
            token,
            sources,
            preview: renderer,
            picked,
            pictures,
        })
    }

    pub fn initialize_selected(&self, session: &mut Session) -> Result<(), String> {
        let ids = session.whole_entity_targets(&session.selected_ids())?;
        self.initialize_many(session, &ids)
    }

    pub fn initialize_many(&self, session: &mut Session, ids: &[u32]) -> Result<(), String> {
        let report = session.resume_model_choices(ids)?;
        *self.picked.borrow_mut() = None;
        self.initialize(session, report)
    }

    pub fn initialize_pick(
        &self,
        session: &mut Session,
        path: &str,
        choose: impl Fn(&str, i32, i32) + 'static,
    ) -> Result<(), String> {
        let report = session.begin_model_pick()?;
        *self.picked.borrow_mut() = Some(Box::new(choose));
        self.initialize(session, report)?;
        self.window.set_path(path.into());
        Ok(())
    }

    fn initialize(&self, session: &mut Session, report: serde_json::Value) -> Result<(), String> {
        let token = report["token"].as_u64().unwrap();
        if let Some(previous) = self.token.get()
            && previous != token
        {
            let _ = session.cancel_model_choice(previous);
        }
        self.token.set(Some(token));
        self.window.set_query("".into());
        self.window.set_group(ALL.into());
        self.window.set_source_index(0);
        self.sources.borrow_mut().clear();
        load_catalog(&self.window, session, &mut self.sources.borrow_mut(), 0);
        present_targets(&self.window, &report);
        self.window
            .set_path(report["path"].as_str().unwrap_or_default().into());
        let skin = report["skin"]
            .as_u64()
            .unwrap_or(0)
            .min(i32::MAX as u64 - 1) as i32;
        self.window.set_skin_count(skin + 1);
        self.window.set_skin(skin);
        self.window
            .set_body(report["body"].as_u64().unwrap_or(0).min(i32::MAX as u64) as i32);
        self.window.set_bodygroups(Default::default());
        self.window.set_can_apply(false);
        self.window.set_has_preview(false);
        {
            let mut preview = self.preview.borrow_mut();
            preview.seen = None;
            preview.failed = None;
            preview.dirty = false;
        }
        self.window.set_geometry("".into());
        self.window.set_dimensions("".into());
        self.window.set_provenance("".into());
        self.window.set_materials("".into());
        self.window.set_material_count(0);
        self.window.set_show_files(false);
        self.window.set_message("".into());
        self.window.set_hint(
            if self.window.get_source_mixed() {
                "They differ now. Your choice applies to all of them"
            } else {
                ""
            }
            .into(),
        );
        if !report["asset"].is_null() {
            present(
                &self.window,
                session,
                &report,
                &mut self.preview.borrow_mut(),
            );
        }
        Ok(())
    }

    pub fn refresh(&self, session: &Session) {
        if forget_outdated(&self.pictures.borrow(), session, &self.window.get_rows()) {
            self.window.set_pictures_due(true);
        }
        if let Some(token) = self.token.get() {
            match session.model_choice(token) {
                Ok(report) => {
                    let mut preview = self.preview.borrow_mut();
                    if preview.dirty {
                        self.window.set_can_apply(false);
                    } else {
                        present(&self.window, session, &report, &mut preview);
                    }
                }
                Err(error) => {
                    self.window.set_can_apply(false);
                    self.window.set_message(error.into());
                }
            }
        }
    }
}
