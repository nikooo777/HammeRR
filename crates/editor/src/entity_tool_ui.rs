use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use compiler::decals;
use glam::{DVec2, DVec3};
use map_core::{ObjectId, query::Ray};
use render::Camera;
use slint::{ComponentHandle, ModelRc, VecModel};
use source_formats::fgd::{self, ClassKind};

use crate::docked_tool::Link;
use crate::runtime::DocumentAccess;
use crate::session::{Actor, Pointer, Session, entity_placement::Request};
use crate::{
    AppWindow, AssetKind, EntityChoice, EntityTool,
    ui::{object_icon, preview_image},
};

const MAX_RECENT: usize = 5;
const MAX_CLASSES: usize = 1000;
const MODEL_KEY: &str = "model";
const DEFAULT_CLASS: &str = "light";
const PARTICLE_CLASS: &str = "info_particle_system";
const PARTICLE_KEY: &str = "effect_name";
const COMMON_CLASSES: [&str; 13] = [
    "light",
    "light_spot",
    "light_environment",
    "prop_static",
    "prop_dynamic",
    "prop_physics",
    "info_player_counterterrorist",
    "info_player_terrorist",
    "info_player_start",
    "ambient_generic",
    "env_cubemap",
    "env_sprite",
    "infodecal",
];

pub struct Controller {
    app: slint::Weak<AppWindow>,
    recent: Rc<RefCell<Vec<String>>>,
}

fn family(classname: &str) -> (usize, &'static str) {
    match object_icon(classname, false) {
        "light" | "sun" => (0, "Lights"),
        "prop" => (1, "Props"),
        "player" => (2, "Players"),
        "sound" => (3, "Sounds"),
        "effect" => (4, "Effects"),
        "overlay" => (5, "Decals and sprites"),
        "logic" => (6, "Logic"),
        "path" => (7, "Paths and ropes"),
        "camera" => (8, "Cameras"),
        _ => (9, "Other"),
    }
}

fn section<'a>(heading: &str, names: impl Iterator<Item = &'a str>) -> Vec<EntityChoice> {
    names
        .enumerate()
        .map(|(index, name)| EntityChoice {
            classname: name.into(),
            kind: object_icon(name, false).into(),
            heading: if index == 0 { heading } else { "" }.into(),
        })
        .collect()
}

fn grouped_choices(session: &Session, recent: &[String]) -> Vec<EntityChoice> {
    let known = |name: &&str| {
        session
            .definitions()
            .class(name)
            .is_some_and(|class| class.kind == ClassKind::Point)
    };
    let mut choices = section("Recent", recent.iter().map(String::as_str));
    choices.extend(section("Common", COMMON_CLASSES.into_iter().filter(known)));
    let mut families = BTreeMap::<(usize, &str), Vec<&str>>::new();
    for class in session.search_entity_classes("", Some(ClassKind::Point), MAX_CLASSES) {
        families
            .entry(family(&class.name))
            .or_default()
            .push(&class.name);
    }
    for ((_, heading), mut names) in families {
        names.sort_unstable();
        choices.extend(section(heading, names.into_iter()));
    }
    choices
}

pub fn ranked_classes<'a>(
    session: &'a Session,
    filter: &str,
    kind: ClassKind,
) -> Vec<(u8, &'a fgd::Class)> {
    let mut classes = session
        .search_entity_classes(filter, Some(kind), MAX_CLASSES)
        .into_iter()
        .map(|class| {
            let name = class.name.to_ascii_lowercase();
            let rank = if name == filter {
                0
            } else if name.starts_with(filter) {
                1
            } else if name.contains(filter) {
                2
            } else {
                3
            };
            (rank, class)
        })
        .collect::<Vec<_>>();
    classes.sort_by(|(rank, class), (other_rank, other)| {
        (rank, &class.name).cmp(&(other_rank, &other.name))
    });
    classes
}

fn matching_choices(session: &Session, filter: &str) -> Vec<EntityChoice> {
    let classes = ranked_classes(session, filter, ClassKind::Point);
    let exact = classes.first().is_some_and(|(rank, _)| *rank == 0);
    let mut choices = section("", classes.iter().map(|(_, class)| class.name.as_str()));
    let valid = filter
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || letter == '_');
    if !exact && valid {
        choices.extend(section("Not in the FGD", std::iter::once(filter)));
    }
    choices
}

fn list_classes(tool: &EntityTool, session: &Session, recent: &[String]) {
    let filter = tool.get_filter().trim().to_ascii_lowercase();
    let choices = if filter.is_empty() {
        grouped_choices(session, recent)
    } else {
        matching_choices(session, &filter)
    };
    let kept = filter.is_empty()
        && choices
            .iter()
            .any(|choice| choice.classname == tool.get_classname());
    if !kept
        && let Some(first) = choices.first()
        && first.classname != tool.get_classname()
    {
        tool.set_classname(first.classname.clone());
        tool.set_message("".into());
    }
    tool.set_choices(ModelRc::new(VecModel::from(choices)));
    describe(tool, session);
}

fn first_sentence(text: &str) -> &str {
    let text = text.trim();
    let end = [". ", ".\n", "\n"]
        .iter()
        .filter_map(|mark| text.find(mark))
        .min()
        .map_or(text.len(), |at| at + 1);
    text[..end].trim_end()
}

fn describe(tool: &EntityTool, session: &Session) {
    let classname = tool.get_classname();
    let class = session.definitions().class(&classname);
    tool.set_description(
        class
            .map_or("This class is not in the loaded FGD.", |class| {
                first_sentence(&class.description)
            })
            .into(),
    );
    tool.set_has_model(
        class
            .and_then(|class| class.property(MODEL_KEY))
            .is_some_and(|property| property.kind == "studio"),
    );
    let asset_label = asset_field(session, &classname).map_or("", |(_, label)| label);
    if tool.get_asset_label() != asset_label {
        tool.set_asset("".into());
        tool.set_asset_label(asset_label.into());
    }
    let decal = decals::is_class(&classname);
    tool.set_decal(decal);
    if decal && tool.get_material().is_empty() {
        let texture = class
            .and_then(|class| class.property(decals::TEXTURE_KEY))
            .and_then(|property| property.default.as_deref())
            .unwrap_or_default();
        tool.set_material(texture.into());
    }
    show_material(tool, session);
}

fn asset_field(session: &Session, classname: &str) -> Option<(String, &'static str)> {
    if classname.eq_ignore_ascii_case(PARTICLE_CLASS) {
        return Some((PARTICLE_KEY.into(), "Effect"));
    }
    session
        .definitions()
        .class(classname)?
        .properties
        .iter()
        .find(|property| property.kind == "sound" && !property.read_only)
        .map(|property| (property.name.clone(), "Sound"))
}

pub fn offer(tool: &EntityTool, kind: AssetKind, asset: &slint::SharedString) {
    match kind {
        AssetKind::Models if tool.get_has_model() => {
            tool.set_model(asset.clone());
            tool.set_skin(0);
            tool.set_body(0);
        }
        AssetKind::Sounds if tool.get_asset_label() == "Sound" => tool.set_asset(asset.clone()),
        AssetKind::Particles if tool.get_asset_label() == "Effect" => {
            tool.set_asset(asset.clone());
        }
        _ => {}
    }
}

fn show_material(tool: &EntityTool, session: &Session) {
    if tool.get_decal() {
        tool.set_material_image(
            session
                .material_preview(&tool.get_material())
                .ok()
                .map(|image| preview_image(&image))
                .unwrap_or_default(),
        );
    }
}

fn request(tool: &EntityTool, session: &Session) -> Result<Request, String> {
    let mut properties = BTreeMap::new();
    if tool.get_has_model() {
        let model = tool.get_model().trim().to_owned();
        if model.is_empty() {
            return Err("Choose a model first.".into());
        }
        properties.insert(MODEL_KEY.into(), model);
        for (key, value) in [("skin", tool.get_skin()), ("body", tool.get_body())] {
            if value != 0 {
                properties.insert(key.into(), value.to_string());
            }
        }
    }
    let asset = tool.get_asset().trim().to_owned();
    if let Some((key, _)) =
        asset_field(session, &tool.get_classname()).filter(|_| !asset.is_empty())
    {
        if key == PARTICLE_KEY {
            properties.insert("start_active".into(), "1".into());
        }
        properties.insert(key, asset);
    }
    if tool.get_decal() {
        let texture = tool.get_material().trim().to_owned();
        if texture.is_empty() {
            return Err("Choose a decal material first.".into());
        }
        properties.insert(decals::TEXTURE_KEY.into(), texture);
    }
    Ok(Request {
        classname: tool.get_classname().trim().into(),
        properties,
        offset: tool
            .get_distance()
            .trim()
            .parse()
            .map_err(|_| "Enter the distance as a number.")?,
        align: tool.get_tilt(),
        snap: session.spatial().snap,
    })
}

fn release_draft(session: &mut Session) {
    let report = session.get_entity_placement();
    let draft = &report["draft"];
    let Some(token) = draft["token"].as_u64() else {
        return;
    };
    let token = if draft["owner"] == Actor::User.label() {
        Some(token)
    } else {
        session
            .review_entity_placement(Actor::User, token)
            .ok()
            .and_then(|report| report["draft"]["token"].as_u64())
    };
    if let Some(token) = token {
        let _ = session.cancel_entity_placement(Actor::User, token);
    }
}

fn place_on_surface(
    session: &mut Session,
    request: Request,
    camera: Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let ndc = pointer.ndc();
    let (origin, direction) = camera.ray(
        ndc.x as f32,
        ndc.y as f32,
        pointer.size.0 as f32 / pointer.size.1 as f32,
    );
    let ray = Ray {
        origin: origin.as_dvec3(),
        direction: direction.as_dvec3(),
    };
    let snapped = request.snap;
    let result = place_along_ray(session, request.clone(), ray);
    if result.is_err() && snapped {
        return place_along_ray(
            session,
            Request {
                snap: false,
                ..request
            },
            ray,
        );
    }
    result
}

fn place_along_ray(session: &mut Session, request: Request, ray: Ray) -> Result<(), String> {
    let snapshot = session.get_entity_placement()["snapshot"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let report = session.begin_entity_placement(Actor::User, request, &snapshot)?;
    let token = report["draft"]["token"]
        .as_u64()
        .ok_or("The entity could not be prepared.")?;
    let placed = session
        .pick_entity_placement(Actor::User, token, ray)
        .and_then(|_| session.apply_entity_placement(Actor::User, token));
    if placed.is_err() {
        let _ = session.cancel_entity_placement(Actor::User, token);
    }
    placed.map(|_| ())
}

fn point_entity_origin(session: &Session) -> Option<DVec3> {
    let [ObjectId::Entity(id)] = session.selected_ids()[..] else {
        return None;
    };
    let entity = session.document().entity(id)?;
    let origin = fgd::vector(entity.properties.get("origin")?, 3)?;
    Some(DVec3::from_slice(&origin))
}

fn selection_depth(session: &Session, axis: usize) -> Option<f64> {
    point_entity_origin(session)
        .map(|origin| origin[axis])
        .or_else(|| {
            let (mins, maxs) = session.selection_bounds()?;
            let center = (mins[axis] + maxs[axis]) * 0.5;
            Some(center.round())
        })
        .filter(|depth| depth.is_finite())
}

fn place_on_plane(
    session: &mut Session,
    request: Request,
    camera: Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let plane = session.polygon_drawing_plane(camera, pointer)?;
    let point = session.polygon_corner_at(camera, pointer, plane.axis, plane.position)?;
    let [u, v, w] = plane.axis.indices();
    let mut origin = DVec3::ZERO;
    origin[u] = point.x;
    origin[v] = point.y;
    origin[w] = selection_depth(session, w).unwrap_or(plane.position);
    session.create_entity(
        Actor::User,
        &request.classname,
        Some(origin),
        request.properties,
    )?;
    Ok(())
}

impl Controller {
    pub fn new(app: &AppWindow, access: &DocumentAccess) -> Self {
        let link = Link::new(app, access);
        let recent = Rc::new(RefCell::new(Vec::new()));
        let tool = app.global::<EntityTool>();
        tool.on_filter_changed({
            let (link, recent) = (link.clone(), recent.clone());
            move || {
                link.with(|app, session| {
                    list_classes(&app.global::<EntityTool>(), session, &recent.borrow());
                });
            }
        });
        tool.on_choose({
            let link = link.clone();
            move |classname| {
                link.with(|app, session| {
                    let tool = app.global::<EntityTool>();
                    tool.set_classname(classname);
                    tool.set_message("".into());
                    tool.set_summary("".into());
                    describe(&tool, session);
                });
            }
        });
        tool.on_material_changed({
            let link = link.clone();
            move || {
                link.with(|app, session| show_material(&app.global::<EntityTool>(), session));
            }
        });
        tool.on_cancel({
            let link = link.clone();
            move || link.finish()
        });
        tool.on_place_at_center({
            let (link, recent) = (link, recent.clone());
            move || {
                link.with(|app, session| {
                    let size = (
                        app.get_viewport_width().round().max(1.0) as u32,
                        app.get_viewport_height().round().max(1.0) as u32,
                    );
                    let pointer = Pointer {
                        position: DVec2::new(f64::from(size.0), f64::from(size.1)) * 0.5,
                        size,
                    };
                    let camera = session.camera();
                    place(app, session, &recent, camera, pointer);
                });
            }
        });
        Self {
            app: app.as_weak(),
            recent,
        }
    }

    pub fn open(&self, session: &mut Session) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let tool = app.global::<EntityTool>();
        tool.set_filter("".into());
        tool.set_message("".into());
        tool.set_summary("".into());
        let draft = session.get_entity_placement()["draft"].clone();
        if let Some(classname) = draft["classname"].as_str() {
            tool.set_classname(classname.into());
            tool.set_tilt(draft["align"] == true);
            if let Some(model) = draft["properties"][MODEL_KEY].as_str() {
                tool.set_model(model.into());
            }
        } else if tool.get_classname().is_empty() {
            tool.set_classname(DEFAULT_CLASS.into());
        }
        list_classes(&tool, session, &self.recent.borrow());
    }

    pub fn refresh_classes(&self, session: &Session) {
        if let Some(app) = self.app.upgrade() {
            list_classes(&app.global::<EntityTool>(), session, &self.recent.borrow());
        }
    }

    pub fn place(&self, session: &mut Session, camera: Camera, pointer: Pointer) {
        if let Some(app) = self.app.upgrade() {
            place(&app, session, &self.recent, camera, pointer);
        }
    }

    pub fn choose_material(&self, session: &Session, material: &str) {
        if let Some(app) = self.app.upgrade() {
            let tool = app.global::<EntityTool>();
            tool.set_material(material.into());
            show_material(&tool, session);
        }
    }
}

pub fn place_asset(
    session: &mut Session,
    classname: &str,
    properties: BTreeMap<String, String>,
    camera: Camera,
    pointer: Pointer,
) -> Result<(), String> {
    let request = Request {
        classname: classname.into(),
        properties,
        offset: 0.0,
        align: false,
        snap: session.spatial().snap,
    };
    place_in_view(session, request, camera, pointer)
}

fn place_in_view(
    session: &mut Session,
    request: Request,
    camera: Camera,
    pointer: Pointer,
) -> Result<(), String> {
    release_draft(session);
    if camera.projection.axes().is_some() {
        place_on_plane(session, request, camera, pointer)
    } else {
        place_on_surface(session, request, camera, pointer)
    }
}

fn place(
    app: &AppWindow,
    session: &mut Session,
    recent: &RefCell<Vec<String>>,
    camera: Camera,
    pointer: Pointer,
) {
    let tool = app.global::<EntityTool>();
    let classname = tool.get_classname().to_string();
    let result = request(&tool, session)
        .and_then(|request| place_in_view(session, request, camera, pointer));
    match result {
        Ok(()) => {
            tool.set_message("".into());
            tool.set_summary(
                format!(
                    "Placed {classname}. Click for another one, or set it up in the Inspector tab."
                )
                .into(),
            );
            let mut recent = recent.borrow_mut();
            recent.retain(|name| *name != classname);
            recent.insert(0, classname);
            recent.truncate(MAX_RECENT);
        }
        Err(error) => tool.set_message(error.into()),
    }
}
