use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

use editor_core::materials::CatalogFilter;
use map_core::{ObjectId, edit::FaceTarget, query::Ray};
use render::Camera;
use serde_json::Value;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use crate::asset_catalog::{self, ALL, PAGE_SIZE};
use crate::docked_tool::Link;
use crate::model_preview::PreviewRenderer;
use crate::runtime::DocumentAccess;
use crate::session::prefabs::{Placement, ThumbnailStyle};
use crate::session::{Actor, Pointer, Session};
use crate::ui::{pixels_image, preview_image};
use crate::{
    AppWindow, AssetGroup, AssetKind, AssetShelf, AssetTile, DockedTool, EntityTool, OverlayTool,
    PasteTool, TextureTool, entity_tool_ui, paste_ui,
};

const USED: &str = "used";
const PICTURE_SIZE: (u32, u32) = (224, 152);
const MAX_MODEL_PICTURES: usize = 512;
const DRAWING_TIME: Duration = Duration::from_millis(12);
const SOUND_CLASS: &str = "ambient_generic";
const PLAY_FROM_START: &str = "0";
const PARTICLE_CLASS: &str = "info_particle_system";
const STATIC_PROP_CLASS: &str = "prop_static";
const MOVING_PROP_CLASS: &str = "prop_dynamic";

#[derive(Clone, PartialEq)]
struct Request {
    kind: AssetKind,
    query: String,
    group: String,
}

#[derive(PartialEq)]
struct Shown {
    request: Request,
    document: u64,
    materials: u64,
    prefabs: u64,
    favorites: u64,
}

struct Page {
    groups: ModelRc<AssetGroup>,
    tiles: Vec<AssetTile>,
    total: usize,
    label: SharedString,
}

#[derive(Default)]
struct ModelPictures {
    renderer: PreviewRenderer,
    drawn: HashMap<String, Result<slint::Image, String>>,
    materials: u64,
}

#[derive(Default)]
struct State {
    remembered: RefCell<HashMap<i32, Request>>,
    shown: RefCell<Option<Shown>>,
    models: RefCell<ModelPictures>,
    playing: Cell<Option<u64>>,
}

pub struct Controller {
    app: slint::Weak<AppWindow>,
    state: Rc<State>,
}

fn request(shelf: &AssetShelf) -> Request {
    Request {
        kind: shelf.get_kind(),
        query: shelf.get_query().into(),
        group: shelf.get_group().into(),
    }
}

fn first_request(kind: AssetKind) -> Request {
    Request {
        kind,
        query: String::new(),
        group: if kind == AssetKind::Materials {
            USED
        } else {
            ALL
        }
        .into(),
    }
}

fn shown(session: &Session, request: Request) -> Shown {
    Shown {
        request,
        document: session.document_generation(),
        materials: session.materials().generation(),
        prefabs: session.prefab_registry_serial(),
        favorites: session.material_favorites_serial(),
    }
}

fn path_tile(path: &str, root: &str, extension: &str) -> AssetTile {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    AssetTile {
        id: path.into(),
        name: name.trim_end_matches(extension).into(),
        detail: folder.trim_start_matches(root).into(),
        ..Default::default()
    }
}

fn material_page(session: &mut Session, request: &Request, start: usize) -> Result<Page, String> {
    let favorites = session.material_favorites_snapshot();
    let catalog = session.material_catalog_filtered_with_favorites(
        &request.query,
        &request.group,
        start,
        PAGE_SIZE,
        &CatalogFilter::default(),
        &favorites,
    )?;
    Ok(Page {
        groups: asset_catalog::group_rows(
            catalog
                .groups
                .iter()
                .map(|group| (group.id.as_str(), group.label.as_str(), group.count)),
        ),
        tiles: catalog
            .entries
            .iter()
            .map(|entry| path_tile(&entry.name, "", ""))
            .collect(),
        total: catalog.total,
        label: asset_catalog::count_label(catalog.total, "material", "materials"),
    })
}

fn report_page(
    report: &Value,
    [singular, plural]: [&str; 2],
    tile: impl Fn(&Value) -> AssetTile,
) -> Page {
    let total = asset_catalog::total(report);
    Page {
        groups: asset_catalog::report_group_rows(report),
        tiles: report["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(tile)
            .collect(),
        total,
        label: asset_catalog::count_label(total, singular, plural),
    }
}

fn model_page(session: &mut Session, request: &Request, start: usize) -> Result<Page, String> {
    let report = session.browse_models(&request.query, &request.group, start, PAGE_SIZE)?;
    Ok(report_page(&report, ["model", "models"], |row| {
        path_tile(row["path"].as_str().unwrap_or_default(), "models/", ".mdl")
    }))
}

fn sound_page(session: &mut Session, request: &Request, start: usize) -> Result<Page, String> {
    let report = session.browse_sounds(&request.query, &request.group, start, PAGE_SIZE)?;
    Ok(report_page(&report, ["sound", "sounds"], |row| {
        let value = row["value"].as_str().unwrap_or_default();
        if row["kind"] == "file" {
            path_tile(value, "", "")
        } else {
            AssetTile {
                id: value.into(),
                name: value.into(),
                detail: row["source"].as_str().unwrap_or_default().into(),
                ..Default::default()
            }
        }
    }))
}

fn particle_page(session: &mut Session, request: &Request, start: usize) -> Result<Page, String> {
    let report = session.browse_particles(&request.query, &request.group, start, PAGE_SIZE)?;
    Ok(report_page(&report, ["effect", "effects"], |row| {
        let name = row["name"].as_str().unwrap_or_default();
        AssetTile {
            id: name.into(),
            name: name.into(),
            detail: row["source"]
                .as_str()
                .unwrap_or_default()
                .trim_start_matches("particles/")
                .into(),
            ..Default::default()
        }
    }))
}

fn prefab_page(session: &Session, request: &Request, start: usize) -> Result<Page, String> {
    let category = request.group.strip_prefix("category:");
    let report =
        session.prefab_report_filtered(&request.query, category, &[], start, PAGE_SIZE, None);
    if let Some(error) = report["error"].as_str() {
        return Err(error.into());
    }
    let mut page = report_page(&report, ["prefab", "prefabs"], |row| {
        let name = row["name"].as_str().unwrap_or_default();
        AssetTile {
            id: name.into(),
            name: name.trim_end_matches(".vmf").into(),
            detail: row["organization"]["category"]
                .as_str()
                .unwrap_or_default()
                .into(),
            ..Default::default()
        }
    });
    let groups = std::iter::once((ALL.to_owned(), "All prefabs".to_owned())).chain(
        report["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|category| !category.is_empty())
            .map(|category| (format!("category:{category}"), category.to_owned())),
    );
    page.groups = ModelRc::new(VecModel::from(
        groups
            .enumerate()
            .map(|(index, (id, label))| AssetGroup {
                id: id.into(),
                label: label.into(),
                heading: if index == 1 { "CATEGORIES" } else { "" }.into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ));
    Ok(page)
}

fn page(session: &mut Session, request: &Request, start: usize) -> Result<Page, String> {
    match request.kind {
        AssetKind::Materials => material_page(session, request, start),
        AssetKind::Models => model_page(session, request, start),
        AssetKind::Sounds => sound_page(session, request, start),
        AssetKind::Particles => particle_page(session, request, start),
        AssetKind::Prefabs => prefab_page(session, request, start),
    }
}

fn load(shelf: &AssetShelf, session: &mut Session, state: &State, start: usize) {
    let mut request = request(shelf);
    let searching = state
        .shown
        .borrow()
        .as_ref()
        .is_some_and(|shown| shown.request.query != request.query);
    if searching && !request.query.is_empty() && request.group == USED {
        request.group = ALL.into();
    }
    let mut result = page(session, &request, start);
    let missing = result.as_ref().is_ok_and(|page| {
        (page.total == 0 && request.group == USED)
            || !page.groups.iter().any(|group| group.id == request.group)
    });
    if missing && request.group != ALL {
        request.group = ALL.into();
        result = page(session, &request, start);
    }
    shelf.set_group(request.group.clone().into());
    match result {
        Ok(page) => {
            shelf.set_message("".into());
            shelf.set_groups(page.groups);
            shelf.set_total(page.total as i32);
            shelf.set_count_label(page.label);
            shelf.set_tiles(asset_catalog::extend_rows(
                shelf.get_tiles(),
                start,
                page.tiles,
            ));
        }
        Err(error) => {
            shelf.set_message(error.into());
            shelf.set_total(0);
            shelf.set_count_label("".into());
            shelf.set_tiles(ModelRc::default());
        }
    }
    shelf.set_can_apply(applicable(session, shelf.get_kind()));
    shelf.set_pictures_due(true);
    state.shown.replace(Some(shown(session, request)));
}

fn model_picture(
    pictures: &mut ModelPictures,
    session: &Session,
    path: &str,
) -> Result<slint::Image, String> {
    let generation = session.materials().generation();
    if pictures.materials != generation || pictures.drawn.len() >= MAX_MODEL_PICTURES {
        pictures.drawn.clear();
        pictures.materials = generation;
    }
    if let Some(drawn) = pictures.drawn.get(path) {
        return drawn.clone();
    }
    let (width, height) = PICTURE_SIZE;
    let drawn = pictures
        .renderer
        .render(session, path, 0, 0, width, height)
        .map(|pixels| pixels_image(&pixels, width, height));
    pictures.drawn.insert(path.into(), drawn.clone());
    drawn
}

fn picture(
    session: &mut Session,
    state: &State,
    kind: AssetKind,
    id: &str,
) -> Result<Option<slint::Image>, String> {
    match kind {
        AssetKind::Materials => session
            .material_preview(id)
            .map(|preview| preview.image.is_some().then(|| preview_image(&preview))),
        AssetKind::Models => model_picture(&mut state.models.borrow_mut(), session, id).map(Some),
        AssetKind::Prefabs => session
            .prefab_thumbnail_with_style(id, false, ThumbnailStyle::Flat)
            .map(|thumbnail| {
                let image = &thumbnail.image;
                Some(pixels_image(&image.pixels, image.width, image.height))
            }),
        AssetKind::Sounds | AssetKind::Particles => Ok(None),
    }
}

fn draw_pictures(
    shelf: &AssetShelf,
    session: &mut Session,
    state: &State,
    first: usize,
    count: usize,
) {
    let kind = shelf.get_kind();
    if matches!(kind, AssetKind::Sounds | AssetKind::Particles) {
        shelf.set_pictures_due(false);
        return;
    }
    let tiles = shelf.get_tiles();
    let started = Instant::now();
    for index in first..(first + count).min(tiles.row_count()) {
        let Some(mut tile) = tiles.row_data(index) else {
            break;
        };
        if tile.pictured || !tile.status.is_empty() {
            continue;
        }
        if started.elapsed() > DRAWING_TIME {
            return;
        }
        match picture(session, state, kind, &tile.id) {
            Ok(Some(image)) => {
                tile.picture = image;
                tile.pictured = true;
            }
            Ok(None) | Err(_) => tile.status = "No picture".into(),
        }
        tiles.set_row_data(index, tile);
    }
    shelf.set_pictures_due(false);
}

fn selected_entities(session: &Session) -> Vec<u32> {
    session
        .selected_ids()
        .into_iter()
        .filter_map(|id| match id {
            ObjectId::Entity(id) => Some(id),
            ObjectId::Solid(_) => None,
        })
        .collect()
}

fn applicable(session: &Session, kind: AssetKind) -> bool {
    let entities = selected_entities(session);
    match kind {
        AssetKind::Materials => {
            !session.selected_faces().is_empty() || !session.selection().is_empty()
        }
        AssetKind::Models => !entities.is_empty() && session.entities_take_model(&entities),
        AssetKind::Sounds => !entities.is_empty() && session.entities_take_sound(&entities),
        AssetKind::Particles => !entities.is_empty() && session.entities_take_particle(&entities),
        AssetKind::Prefabs => false,
    }
}

fn token(report: &Value) -> Result<u64, String> {
    report["token"]
        .as_u64()
        .ok_or_else(|| "The selection could not be changed.".into())
}

fn apply(session: &mut Session, kind: AssetKind, id: &str) -> Result<(), String> {
    let entities = selected_entities(session);
    match kind {
        AssetKind::Materials => {
            let targets = session.material_targets();
            session.apply_material(Actor::User, &targets, id).map(drop)
        }
        AssetKind::Models => {
            let token = token(&session.begin_model_choices(&entities)?)?;
            let applied = session
                .choose_model(token, id, 0)
                .and_then(|_| session.apply_model_choice(Actor::User, token));
            if applied.is_err() {
                let _ = session.cancel_model_choice(token);
            }
            applied.map(drop)
        }
        AssetKind::Sounds => {
            let report = session.begin_sound_choices(&entities, None, false)?;
            let token = token(&report)?;
            let applied = if report["key"].is_null() {
                Err("This entity has several sounds. Choose one of them in the Inspector.".into())
            } else {
                session
                    .choose_sound(token, id, 0)
                    .and_then(|_| session.apply_sound_choice(Actor::User, token))
            };
            if applied.is_err() {
                let _ = session.cancel_sound_choice(token);
            }
            applied.map(drop)
        }
        AssetKind::Particles => {
            let token = token(&session.begin_particle_choices(&entities, false)?)?;
            let applied = session
                .choose_particle(token, id)
                .and_then(|_| session.apply_particle_choice(Actor::User, token));
            if applied.is_err() {
                let _ = session.cancel_particle_choice(token);
            }
            applied.map(drop)
        }
        AssetKind::Prefabs => Err("Place a prefab in the map instead.".into()),
    }
}

fn stop_sound(shelf: &AssetShelf, session: &mut Session, state: &State) {
    if let Some(token) = state.playing.take() {
        let _ = session.stop_sound_preview(token);
    }
    shelf.set_playing("".into());
}

fn sound_facts(sound: &Value) -> String {
    let channels = sound["channels"].as_u64().map(|channels| match channels {
        1 => "mono".to_owned(),
        2 => "stereo".to_owned(),
        _ => format!("{channels} channels"),
    });
    let duration = sound["duration"]
        .as_f64()
        .map(|duration| format!("{duration:.1} s"));
    let loops = (sound["loops"] == true).then(|| "loops".to_owned());
    [duration, channels, loops]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn play_sound(shelf: &AssetShelf, session: &mut Session, state: &State, id: &str) {
    let again = shelf.get_playing() == id;
    stop_sound(shelf, session, state);
    if again {
        return;
    }
    match session.play_sound_preview(id, 0, None) {
        Ok(report) => {
            state.playing.set(report["token"].as_u64());
            shelf.set_playing(id.into());
            shelf.set_chosen_detail(sound_facts(&report["sound"]).into());
        }
        Err(error) => shelf.set_message(error.into()),
    }
}

fn entity_for(
    session: &mut Session,
    kind: AssetKind,
    id: &str,
) -> Result<(&'static str, BTreeMap<String, String>), String> {
    let property = |key: &str, value: &str| (key.to_owned(), value.to_owned());
    Ok(match kind {
        AssetKind::Models => (
            if session.model_is_static(id)? {
                STATIC_PROP_CLASS
            } else {
                MOVING_PROP_CLASS
            },
            BTreeMap::from([property("model", id)]),
        ),
        AssetKind::Sounds => {
            let mut properties = BTreeMap::from([property("message", id)]);
            if session.inspect_sound(id, 0)?["loops"] == true {
                properties.extend([property("spawnflags", PLAY_FROM_START)]);
            }
            (SOUND_CLASS, properties)
        }
        AssetKind::Particles => (
            PARTICLE_CLASS,
            BTreeMap::from([property("effect_name", id), property("start_active", "1")]),
        ),
        AssetKind::Materials | AssetKind::Prefabs => {
            return Err("This cannot be placed as an entity.".into());
        }
    })
}

fn preview_prefab(session: &mut Session, name: &str) -> Result<(), String> {
    let report = session.prefab_report("", 0, 1, None);
    let position = session.placement_origin();
    session
        .preview_prefab_placement(
            Actor::User,
            name,
            Placement {
                position,
                ..Default::default()
            },
            true,
            report["snapshot"].as_str().unwrap_or_default(),
        )
        .map(drop)
}

fn feed_open_tool(app: &AppWindow, kind: AssetKind, id: &SharedString) {
    let open = app.get_docked_tool();
    match kind {
        AssetKind::Materials if open == DockedTool::Texture => {
            let tool = app.global::<TextureTool>();
            tool.set_material(id.clone());
            tool.invoke_material_changed();
        }
        AssetKind::Materials if open == DockedTool::Overlay => {
            let tool = app.global::<OverlayTool>();
            tool.set_material(id.clone());
            tool.invoke_material_changed();
        }
        AssetKind::Materials
            if open == DockedTool::Entity && app.global::<EntityTool>().get_decal() =>
        {
            let tool = app.global::<EntityTool>();
            tool.set_material(id.clone());
            tool.invoke_material_changed();
        }
        AssetKind::Materials => {
            app.set_material(id.clone());
            app.invoke_material_changed();
        }
        AssetKind::Models | AssetKind::Sounds | AssetKind::Particles
            if open == DockedTool::Entity =>
        {
            entity_tool_ui::offer(&app.global::<EntityTool>(), kind, id);
        }
        _ => {}
    }
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let state = Rc::new(State::default());
        let shelf = app.global::<AssetShelf>();
        shelf.set_group(first_request(shelf.get_kind()).group.into());
        shelf.on_kind_chosen({
            let (link, state) = (link.clone(), state.clone());
            move |kind| {
                link.with(|app, session| {
                    let shelf = app.global::<AssetShelf>();
                    stop_sound(&shelf, session, &state);
                    let mut remembered = state.remembered.borrow_mut();
                    remembered.insert(shelf.get_kind() as i32, request(&shelf));
                    let next = remembered
                        .remove(&(kind as i32))
                        .unwrap_or_else(|| first_request(kind));
                    drop(remembered);
                    shelf.set_kind(kind);
                    shelf.set_query(next.query.into());
                    shelf.set_group(next.group.into());
                    shelf.set_chosen("".into());
                    shelf.set_chosen_detail("".into());
                    state.shown.take();
                    load(&shelf, session, &state, 0);
                });
            }
        });
        shelf.on_search({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| load(&app.global::<AssetShelf>(), session, &state, 0));
            }
        });
        shelf.on_load_more({
            let (link, state) = (link.clone(), state.clone());
            move || {
                link.with(|app, session| {
                    let shelf = app.global::<AssetShelf>();
                    let start = shelf.get_tiles().row_count();
                    load(&shelf, session, &state, start);
                });
            }
        });
        shelf.on_draw_pictures({
            let (link, state) = (link.clone(), state.clone());
            move |first, count| {
                link.with(|app, session| {
                    draw_pictures(
                        &app.global::<AssetShelf>(),
                        session,
                        &state,
                        first.max(0) as usize,
                        count.max(0) as usize,
                    );
                });
            }
        });
        shelf.on_choose({
            let (app, link, state) = (app.as_weak(), link.clone(), state.clone());
            move |id| {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let shelf = app.global::<AssetShelf>();
                shelf.set_chosen(id.clone());
                shelf.set_chosen_detail("".into());
                shelf.set_message("".into());
                let kind = shelf.get_kind();
                feed_open_tool(&app, kind, &id);
                if kind == AssetKind::Sounds {
                    link.with(|_, session| play_sound(&shelf, session, &state, &id));
                }
            }
        });
        shelf.on_apply({
            let link = link.clone();
            move || {
                link.with(|app, session| {
                    let shelf = app.global::<AssetShelf>();
                    let result = apply(session, shelf.get_kind(), &shelf.get_chosen());
                    shelf.set_message(result.err().unwrap_or_default().into());
                });
            }
        });
        shelf.on_place({
            let (app, link) = (app.as_weak(), link);
            move || {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let shelf = app.global::<AssetShelf>();
                let (kind, id) = (shelf.get_kind(), shelf.get_chosen());
                let result = if kind == AssetKind::Prefabs {
                    link.with(|_, session| preview_prefab(session, &id))
                        .map(|result| {
                            result.map(|()| {
                                app.invoke_paste_special();
                                link.with(paste_ui::settle);
                            })
                        })
                } else {
                    link.with(|_, session| entity_for(session, kind, &id))
                        .map(|result| {
                            result.map(|(classname, _)| {
                                app.invoke_place_entity();
                                let tool = app.global::<EntityTool>();
                                tool.invoke_choose(classname.into());
                                entity_tool_ui::offer(&tool, kind, &id);
                            })
                        })
                };
                if let Some(Err(error)) = result {
                    shelf.set_message(error.into());
                }
            }
        });
        Self {
            app: app.as_weak(),
            state,
        }
    }

    pub fn refresh_selection(&self, session: &Session) {
        if let Some(app) = self.app.upgrade()
            && app.get_workspace_assets_visible()
        {
            let shelf = app.global::<AssetShelf>();
            shelf.set_can_apply(applicable(session, shelf.get_kind()));
        }
    }

    pub fn refresh(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let shelf = app.global::<AssetShelf>();
        if !app.get_workspace_assets_visible() {
            if self.state.playing.get().is_some() {
                stop_sound(&shelf, session, &self.state);
            }
            return;
        }
        if let Some(token) = self.state.playing.get() {
            let status = session.sound_preview_status();
            if status["token"].as_u64() != Some(token) || status["state"] != "playing" {
                self.state.playing.set(None);
                shelf.set_playing("".into());
            }
        }
        let current = shown(session, request(&shelf));
        let stale = self.state.shown.borrow().as_ref().is_none_or(|shown| {
            shown.document != current.document
                || shown.materials != current.materials
                || shown.prefabs != current.prefabs
                || shown.favorites != current.favorites
        });
        if stale && !shelf.get_search_due() {
            load(&shelf, session, &self.state, 0);
        }
    }
}

pub fn drop_into_view(
    app: &AppWindow,
    session: &mut Session,
    camera: Camera,
    pointer: Pointer,
) -> Result<bool, String> {
    let shelf = app.global::<AssetShelf>();
    let (kind, id) = (shelf.get_kind(), shelf.get_chosen());
    match kind {
        AssetKind::Materials => {
            let ndc = pointer.ndc();
            let aspect = pointer.size.0 as f32 / pointer.size.1 as f32;
            let (origin, direction) = camera.ray(ndc.x as f32, ndc.y as f32, aspect);
            let hit = session.pick(&Ray {
                origin: origin.as_dvec3(),
                direction: direction.as_dvec3(),
            });
            let Some((solid, side)) = hit.and_then(|hit| hit.solid.zip(hit.side)) else {
                return Err("Drop the material on a brush face.".into());
            };
            let target = FaceTarget::Side { solid, side };
            session
                .apply_material(Actor::User, &[target], &id)
                .map(|_| false)
        }
        AssetKind::Prefabs => preview_prefab(session, &id).map(|()| true),
        AssetKind::Models | AssetKind::Sounds | AssetKind::Particles => {
            let (classname, properties) = entity_for(session, kind, &id)?;
            entity_tool_ui::place_asset(session, classname, properties, camera, pointer)
                .map(|()| false)
        }
    }
}

pub fn drop_prefab(app: &AppWindow, session: &mut Session, camera: Camera, pointer: Pointer) {
    let tool = app.global::<PasteTool>();
    if let Err(error) = paste_ui::place(&tool, session, camera, pointer) {
        tool.set_message(error.into());
    }
}
