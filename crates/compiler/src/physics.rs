use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use glam::DVec3;
use serde::{Deserialize, Serialize};
use source_formats::bsp::{
    Bsp, CollisionHeader, MAX_PHYSICS_BYTES, MAX_PHYSICS_MODELS, MAX_PHYSICS_SOLIDS,
    PhysicsCollision, contents,
};

use crate::emit;
use crate::map::{MAX_COMPILE_COORD, Map};
use crate::{Control, Diagnostic, Report};

pub(crate) mod current;
pub(crate) mod damping;
mod failure;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod native;
pub(super) mod surface_data;
mod terrain;
mod topology;
mod world_keys;

const MAX_REQUEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LIBRARY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONVEXES: usize = 8192;
const MAX_CORNERS: usize = 256;
const MAX_PLANES: usize = 256;
const MAX_SURFACE_PROPERTIES: usize = 127;
const MAX_VERTICES: usize = 1_000_000;
const MAX_MESH_TRIANGLES: usize = 65_536;
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const MASK_SOLID: i32 =
    contents::SOLID | contents::WINDOW | contents::GRATE | contents::MOVEABLE | contents::MONSTER;
const WORLD_MASKS: [i32; 3] = [MASK_SOLID, contents::PLAYERCLIP, contents::MONSTERCLIP];

fn finite_decimal(word: &str) -> Option<f64> {
    let value = word.parse::<f64>().ok()?;
    let significand = word.split(['e', 'E']).next().unwrap_or(word);
    if !value.is_finite()
        || (value == 0.0 && significand.bytes().any(|byte| matches!(byte, b'1'..=b'9')))
    {
        return None;
    }
    Some(value)
}

fn admit_authored_liquid(map: &Map, control: &Control, key: &str) -> Result<(), String> {
    let property = if key == current::WATER_CURRENT_VELOCITY_KEY {
        "Liquid current"
    } else {
        "Liquid damping"
    };
    let world = map
        .entities
        .first()
        .ok_or_else(|| format!("{property} requires a world entity"))?
        .id;
    let mut eligible = false;
    for brush in &map.brushes {
        control.checkpoint()?;
        if brush.contents & (contents::WATER | contents::SLIME) == 0 {
            continue;
        }
        if crate::water::horizontal_surface(map, brush).is_none() {
            return Err(format!(
                "World {world} {key} requires only structural world WATER or SLIME with visible horizontal tops; solid {} is unsupported",
                brush.id
            ));
        }
        eligible = true;
    }
    if !eligible {
        return Err(format!(
            "World {world} {key} requires retained structural world WATER or SLIME"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shape {
    brush: u32,
    corners: Vec<[f32; 3]>,
    planes: Vec<[f32; 4]>,
    faces: Vec<Vec<u16>>,
    #[serde(default)]
    materials: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    contents: i32,
    shapes: Vec<Shape>,
    #[serde(default)]
    surface: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current_hu: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    damping: Option<f32>,
    #[serde(default)]
    surface_property: Option<String>,
    #[serde(default)]
    mass_area: Option<f32>,
    #[serde(default)]
    mesh: Option<Mesh>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mesh {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    #[serde(default)]
    materials: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    index: usize,
    bodies: Vec<Body>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    model_count: usize,
    models: Vec<Model>,
    #[serde(default = "default_materials")]
    materials: Vec<String>,
    #[serde(default)]
    surface_data: Vec<SurfaceData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SurfaceData {
    name: String,
    text: String,
}

#[derive(Debug, Default)]
pub(crate) struct Stats {
    pub models: usize,
    pub solids: usize,
    pub convexes: usize,
    pub bytes: usize,
    pub fluids: usize,
    pub mesh_triangles: usize,
    pub surface_properties: usize,
}

fn default_materials() -> Vec<String> {
    vec!["default".into()]
}

pub(crate) fn valid_surface_property(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 127
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn material_name<'a>(map: &'a Map<'_>, material: usize) -> Result<&'a str, String> {
    let name = &map.materials.get(material).surface_prop;
    if !valid_surface_property(name) {
        return Err(format!(
            "Physics surface property {name:?} must use 1–127 ASCII letters, digits, underscores, dots or dashes"
        ));
    }
    Ok(name)
}

fn material_index(map: &Map, material: usize, names: &mut Vec<String>) -> Result<u8, String> {
    let name = material_name(map, material)?;
    surface_index(name, names)
}

fn surface_index(name: &str, names: &mut Vec<String>) -> Result<u8, String> {
    if let Some(index) = names.iter().position(|value| value == name) {
        return Ok((index + 1) as u8);
    }
    if names.len() == MAX_SURFACE_PROPERTIES {
        return Err("World physics exceeds 127 surface properties including default".into());
    }
    names.push(name.to_owned());
    Ok(names.len() as u8)
}

fn hull(
    map: &Map,
    tag: usize,
    sides: impl Iterator<Item = usize>,
    budget: &mut topology::Budget,
) -> Result<(Shape, Vec<usize>), String> {
    let brush = tag
        .try_into()
        .map_err(|_| "Physics brush index exceeds native bounds")?;
    let source = sides.collect::<Vec<_>>();
    if !(4..=MAX_PLANES).contains(&source.len()) {
        return Err(format!(
            "Physics brush {brush} requires 4–256 source planes"
        ));
    }
    budget.charge(0, source.len() * source.len() * (source.len() + 4))?;
    let native = source
        .iter()
        .map(|&index| {
            let plane = map.planes.get(index);
            let normal = plane.normal.as_vec3();
            [normal.x, normal.y, normal.z, plane.dist as f32]
        })
        .collect::<Vec<_>>();
    let planes = native
        .iter()
        .map(|plane| {
            let normal = DVec3::new(
                f64::from(plane[0]),
                f64::from(plane[1]),
                f64::from(plane[2]),
            );
            let length = normal.length();
            if !length.is_finite() || length == 0.0 || !plane[3].is_finite() {
                return Err(format!("Physics brush {brush} has an invalid native plane"));
            }
            Ok(map_core::Plane {
                normal: normal / length,
                dist: f64::from(plane[3]) / length,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let geometry = map_core::BrushGeometry::from_planes_strict(&planes)
        .map_err(|error| format!("Physics brush {brush}: {error}"))?;
    let shape = topology::build(
        brush,
        geometry
            .faces
            .iter()
            .map(|face| (native[face.side], face.vertices.as_slice())),
        budget,
    )?;
    Ok((shape, geometry.faces.iter().map(|face| face.side).collect()))
}

fn shape(
    map: &Map,
    index: usize,
    materials: Option<&mut Vec<String>>,
    budget: &mut topology::Budget,
    report: &mut Report,
) -> Result<Shape, String> {
    let brush = &map.brushes[index];
    let sides = brush
        .sides
        .iter()
        .filter(|side| !side.bevel)
        .collect::<Vec<_>>();
    let (mut result, sources) = hull(map, index, sides.iter().map(|side| side.plane), budget)
        .inspect_err(|message| {
            let origin = map.entities[brush.entity].origin.unwrap_or(DVec3::ZERO);
            report.diagnostics.push(Diagnostic::error(
                message.clone(),
                Some(format!("solid:{}", brush.id)),
                Some((brush.mins + brush.maxs) * 0.5 + origin),
            ));
        })?;
    if let Some(names) = materials {
        result.materials = sources
            .iter()
            .map(|&index| material_index(map, sides[index].material, names))
            .collect::<Result<_, _>>()?;
    }
    Ok(result)
}

fn plan(
    map: &Map,
    models: &[emit::Model],
    water: &crate::water::Water,
    bsp: &Bsp,
    report: &mut Report,
    control: &Control,
    settings: &Settings<'_>,
) -> Result<Request, String> {
    let mut request = Request {
        model_count: models.len(),
        models: Vec::new(),
        materials: default_materials(),
        surface_data: Vec::new(),
    };
    let mut terrain_properties = None;
    let mut topology_budget = topology::Budget::default();
    let emitted_models = bsp
        .records::<source_formats::bsp::Model>()
        .map_err(|error| error.to_string())?;
    let emitted_faces = bsp
        .records::<source_formats::bsp::Face>()
        .map_err(|error| error.to_string())?;
    if emitted_models.len() != models.len() {
        return Err("Physics model mass requires matching emitted BSP models".into());
    }
    for (model_index, model) in models.iter().enumerate() {
        control.checkpoint()?;
        let mut groups: BTreeMap<i32, Vec<Shape>> = BTreeMap::new();
        let mut model_properties = BTreeSet::new();
        for &index in &map.entities[model.entity].brushes {
            control.checkpoint()?;
            let brush = &map.brushes[index];
            if brush.contents & (contents::WATER | contents::SLIME) != 0 {
                if model_index != 0 || !brush.structural() {
                    report.diagnostics.push(Diagnostic::warning("Engine fluid physics requires structural world water regions; this detail or brush-model liquid is omitted", Some(format!("solid:{}", brush.id)), None));
                }
                continue;
            }
            if model_index == 0 {
                for mask in WORLD_MASKS {
                    if brush.contents & mask != 0 {
                        groups.entry(mask).or_default().push(shape(
                            map,
                            index,
                            Some(&mut request.materials),
                            &mut topology_budget,
                            report,
                        )?);
                    }
                }
            } else if brush.contents & (MASK_SOLID | contents::PLAYERCLIP | contents::MONSTERCLIP)
                != 0
            {
                for side in brush.sides.iter().filter(|side| !side.bevel) {
                    let material = map.materials.get(side.material);
                    if !material.found {
                        return Err(format!(
                            "Brush-model mass requires the missing material {:?}; restore the mounted VMT or assign a valid material to solid {}",
                            material.name, brush.id
                        ));
                    }
                    model_properties.insert(material_name(map, side.material)?.to_owned());
                }
                groups.entry(MASK_SOLID).or_default().push(shape(
                    map,
                    index,
                    Some(&mut request.materials),
                    &mut topology_budget,
                    report,
                )?);
            }
        }
        let default_model =
            model_index > 0 && model_properties.len() == 1 && model_properties.contains("default");
        if default_model {
            for shapes in groups.values_mut() {
                for shape in shapes {
                    shape.materials.clear();
                }
            }
        }
        let mass = if model_index > 0 && !groups.is_empty() {
            let emitted = &emitted_models[model_index];
            let first = usize::try_from(emitted.first_face)
                .map_err(|_| "Negative model mass face offset")?;
            let count = usize::try_from(emitted.face_count)
                .map_err(|_| "Negative model mass face count")?;
            let faces = emitted_faces
                .get(
                    first
                        ..first
                            .checked_add(count)
                            .ok_or("Model mass face count overflow")?,
                )
                .ok_or("Model mass faces escape the emitted BSP array")?;
            let shapes = groups
                .get(&MASK_SOLID)
                .ok_or("Brush-model mass requires solid collision shapes")?;
            Some(model_mass_material(map, shapes, faces)?)
        } else {
            None
        };
        let mut bodies: Vec<_> = WORLD_MASKS
            .into_iter()
            .filter_map(|contents| {
                groups.remove(&contents).map(|shapes| Body {
                    contents,
                    shapes,
                    surface: None,
                    current_hu: None,
                    damping: None,
                    surface_property: mass.as_ref().map(|(name, _)| name.clone()),
                    mass_area: mass.as_ref().map(|(_, area)| *area),
                    mesh: None,
                })
            })
            .collect();
        if model_index == 0 {
            let mut mesh = Mesh {
                vertices: Vec::new(),
                triangles: Vec::new(),
                materials: Vec::new(),
            };
            if let Some(data) = bsp.displacements().map_err(|e| e.to_string())? {
                for (index, terrain) in map.terrains.iter().enumerate() {
                    control.checkpoint()?;
                    if terrain.info.flags().unwrap_or(0) & 2 != 0 {
                        continue;
                    }
                    if mesh.triangles.len() + terrain.indices.len() > MAX_MESH_TRIANGLES {
                        return Err("Terrain physics exceeds its 65,536-triangle budget".into());
                    }
                    let offset = mesh.vertices.len() as u32;
                    let quad = terrain
                        .base
                        .map(|point| emit::stored_vertex(point).as_vec3().to_array());
                    mesh.vertices
                        .extend(data.positions(index, quad).map_err(|e| e.to_string())?);
                    mesh.triangles.extend(
                        terrain
                            .indices
                            .iter()
                            .map(|triangle| triangle.map(|index| index as u32 + offset)),
                    );
                    let material =
                        map.texdata[map.texinfos.infos[terrain.texinfo].texdata as usize];
                    let secondary = map.materials.get(material).surface_prop2.as_deref();
                    if let Some(name) = secondary {
                        if !valid_surface_property(name) {
                            return Err(format!(
                                "Terrain secondary physics surface property {name:?} must use 1–127 ASCII letters, digits, underscores, dots or dashes"
                            ));
                        }
                        if terrain_properties.is_none() {
                            request.surface_data = surface_data::load(settings.fs, settings.sources, control).map_err(|error| {
                                format!("Terrain secondary physics surface properties require mounted surface definitions: {error}")
                            })?;
                            terrain_properties =
                                Some(surface_data::resolve(&request.surface_data)?);
                        }
                        if !terrain_properties.as_ref().unwrap().contains_key(name) {
                            return Err(format!(
                                "Terrain secondary physics surface property {name:?} is not defined by the mounted surface manifest"
                            ));
                        }
                    }
                    let primary = material_index(map, material, &mut request.materials)?;
                    mesh.materials.extend(terrain::materials(
                        &terrain.vertices,
                        &terrain.indices,
                        primary,
                        secondary,
                        &mut request.materials,
                        control,
                    )?);
                }
            }
            if !mesh.triangles.is_empty() {
                bodies.push(Body {
                    contents: MASK_SOLID,
                    shapes: Vec::new(),
                    surface: None,
                    current_hu: None,
                    damping: None,
                    surface_property: None,
                    mass_area: None,
                    mesh: Some(mesh),
                });
            }
            let mut fluids = vec![Vec::new(); water.records.len()];
            for (index, node) in model.tree.nodes.iter().enumerate() {
                control.checkpoint()?;
                let region = water.leaves[index];
                if region >= 0 && !node.solid() && node.split.is_none() {
                    fluids[region as usize].push(
                        hull(
                            map,
                            map.brushes.len() + index,
                            node.volume.sides.iter().map(|side| side.plane),
                            &mut topology_budget,
                        )
                        .map(|(shape, _)| shape)
                        .map_err(|message| {
                            let (mins, maxs) = node.volume.bounds();
                            let message = format!(
                                "{message}; generated fluid hull for world wet leaf {index}"
                            );
                            report.diagnostics.push(Diagnostic::error(
                                message.clone(),
                                None,
                                Some((mins + maxs) * 0.5),
                            ));
                            message
                        })?,
                    );
                }
            }
            for (record, shapes) in water.records.iter().zip(fluids) {
                if shapes.is_empty() {
                    continue;
                }
                let info = &map.texinfos.infos[record.surface_texinfo as usize];
                let material = map.texdata[info.texdata as usize];
                let contents =
                    map.materials.get(material).contents & (contents::WATER | contents::SLIME);
                bodies.push(Body {
                    contents,
                    shapes,
                    surface: Some(record.surface_z),
                    current_hu: map.water_current,
                    damping: map.water_damping,
                    surface_property: None,
                    mass_area: None,
                    mesh: None,
                });
            }
        }
        if !bodies.is_empty() {
            request.models.push(Model {
                index: model_index,
                bodies,
            });
        }
    }
    if request.surface_data.is_empty() && request.models.iter().any(|model| model.index > 0) {
        request.surface_data = surface_data::load(settings.fs, settings.sources, control)?;
    }
    for &carrier in &map.water_analogs {
        let index = crate::water_analog::model_index(carrier, models).inspect_err(|message| {
            report
                .diagnostics
                .push(crate::water_analog::error(map, carrier, message));
        })?;
        let actual = request.models.iter().find(|model| model.index == index);
        let valid = actual.is_some_and(|model| {
            let [body] = model.bodies.as_slice() else {
                return false;
            };
            body.contents == MASK_SOLID
                && body.surface.is_none()
                && body.current_hu.is_none()
                && body.damping.is_none()
                && body.mesh.is_none()
                && body.shapes.len() == 1
                && body.shapes[0].brush as usize == carrier.brush
        });
        if !valid {
            report.diagnostics.push(crate::water_analog::error(
                map,
                carrier,
                "one ordinary inline physics body and convex are required",
            ));
            return Err("Stationary water physics body prerequisite failed".into());
        }
    }
    if map.water_current.is_some()
        && !request
            .models
            .iter()
            .flat_map(|model| &model.bodies)
            .any(|body| body.current_hu.is_some())
    {
        return Err(format!(
            "World {} {} requires emitted structural world WATER or SLIME fluid bodies",
            map.entities[0].id,
            current::WATER_CURRENT_VELOCITY_KEY
        ));
    }
    if map.water_damping.is_some()
        && !request
            .models
            .iter()
            .flat_map(|model| &model.bodies)
            .any(|body| body.damping.is_some())
    {
        return Err(format!(
            "World {} {} requires emitted structural world WATER or SLIME fluid bodies",
            map.entities[0].id,
            damping::WATER_DAMPING_KEY
        ));
    }
    validate(&request)?;
    Ok(request)
}

fn model_mass_material(
    map: &Map,
    shapes: &[Shape],
    faces: &[source_formats::bsp::Face],
) -> Result<(String, f32), String> {
    let mut areas = Vec::with_capacity(faces.len());
    for face in faces {
        let texinfo =
            usize::try_from(face.texinfo).map_err(|_| "Model mass face needs material mapping")?;
        let material = map.texdata[map.texinfos.infos[texinfo].texdata as usize];
        areas.push((material_name(map, material)?.to_owned(), face.area));
    }
    let hidden = if areas.is_empty() {
        let side = shapes
            .iter()
            .flat_map(|shape| &map.brushes[shape.brush as usize].sides)
            .find(|side| !side.bevel)
            .ok_or("Brush-model mass needs an included collision brush side")?;
        Some(material_name(map, side.material)?.to_owned())
    } else {
        None
    };
    surface_data::dominant(&areas, hidden.as_deref())
}

fn validate_materials(materials: &[u8], count: usize, names: usize) -> Result<(), String> {
    if !materials.is_empty()
        && (materials.len() != count
            || materials
                .iter()
                .any(|&index| index == 0 || usize::from(index) > names))
    {
        return Err("Physics surface mappings must match source geometry and declared seven-bit material indices".into());
    }
    Ok(())
}

fn validate(request: &Request) -> Result<(), String> {
    let mut topology_budget = topology::Budget::default();
    for shape in request
        .models
        .iter()
        .flat_map(|model| &model.bodies)
        .flat_map(|body| &body.shapes)
    {
        let (indices, work) = topology::counts(shape)?;
        topology_budget.charge(indices, work)?;
    }
    let properties = surface_data::resolve(&request.surface_data)?;
    if request.models.iter().any(|model| model.index > 0) {
        for name in &request.materials {
            if !properties.contains_key(&name.to_ascii_lowercase()) {
                return Err(format!(
                    "Physics surface property {name:?} is not defined by the mounted surface manifest"
                ));
            }
        }
    }
    if request.materials.is_empty()
        || request.materials.len() > MAX_SURFACE_PROPERTIES
        || request.materials[0] != "default"
        || request
            .materials
            .iter()
            .any(|name| !valid_surface_property(name))
        || request.materials.iter().collect::<BTreeSet<_>>().len() != request.materials.len()
    {
        return Err(
            "Physics requires 1–127 unique safe surface names, starting with default".into(),
        );
    }
    if request.model_count == 0
        || request.model_count > MAX_PHYSICS_MODELS
        || request.models.len() > request.model_count
    {
        return Err("Physics model count exceeds native bounds".into());
    }
    let mut seen_models = BTreeSet::new();
    let mut convexes = 0;
    let mut vertices = 0;
    let mut mesh_triangles = 0;
    let mut uniform_current = None;
    let mut controlled_fluids = 0_usize;
    let mut uniform_damping = None;
    let mut damped_fluids = 0_usize;
    let mut fluids = 0_usize;
    for model in &request.models {
        if model.index >= request.model_count
            || !seen_models.insert(model.index)
            || model.bodies.is_empty()
            || model.bodies.len() > MAX_PHYSICS_SOLIDS
        {
            return Err("Physics request has invalid or duplicate model records".into());
        }
        let mut seen_masks = BTreeSet::new();
        let mut seen_mesh = false;
        for body in &model.bodies {
            if body.surface.is_some() {
                fluids += 1;
            }
            if let Some(value) = body.current_hu {
                if model.index != 0
                    || body.surface.is_none()
                    || body.mesh.is_some()
                    || !matches!(body.contents, contents::WATER | contents::SLIME)
                {
                    return Err(
                        "Authored liquid current requires a structural world WATER or SLIME fluid body"
                            .into(),
                    );
                }
                current::validate(value)?;
                if uniform_current.is_some_and(|previous| previous != value) {
                    return Err(
                        "Authored liquid current must be uniform across all world WATER or SLIME fluids"
                            .into(),
                    );
                }
                uniform_current = Some(value);
                controlled_fluids += 1;
            }
            if let Some(value) = body.damping {
                if model.index != 0
                    || body.surface.is_none()
                    || body.mesh.is_some()
                    || !matches!(body.contents, contents::WATER | contents::SLIME)
                {
                    return Err(
                        "Authored liquid damping requires a structural world WATER or SLIME fluid body"
                            .into(),
                    );
                }
                damping::validate(value)?;
                if uniform_damping.is_some_and(|previous| previous != value) {
                    return Err(
                        "Authored liquid damping must be uniform across all world WATER or SLIME fluids"
                            .into(),
                    );
                }
                uniform_damping = Some(value);
                damped_fluids += 1;
            }
            if let Some(name) = &body.surface_property
                && (model.index == 0
                    || body.surface.is_some()
                    || body.mesh.is_some()
                    || !valid_surface_property(name))
            {
                return Err("Brush-model mass surface properties require a non-fluid body and a safe 1–127-character property name".into());
            }
            if model.index > 0 {
                let property = body
                    .surface_property
                    .as_deref()
                    .ok_or("Brush-model mass requires its dominant surface property")?;
                let values = properties.get(&property.to_ascii_lowercase()).ok_or_else(|| {
                    format!("Brush-model mass surface property {property:?} is not defined by the mounted surface manifest")
                })?;
                values.validate(property)?;
                if !body
                    .mass_area
                    .is_some_and(|area| area.is_finite() && area > 0.0)
                {
                    return Err(
                        "Brush-model mass requires finite positive emitted surface area".into(),
                    );
                }
            } else if body.mass_area.is_some() {
                return Err("Mass surface area requires a brush-model body".into());
            }
            if let Some(mesh) = &body.mesh {
                validate_materials(
                    &mesh.materials,
                    mesh.triangles.len(),
                    request.materials.len(),
                )?;
                if model.index != 0
                    || body.surface.is_some()
                    || !body.shapes.is_empty()
                    || body.contents != MASK_SOLID
                    || seen_mesh
                {
                    return Err(
                        "Terrain mesh physics requires one separate world solid body".into(),
                    );
                }
                seen_mesh = true;
                vertices += mesh.vertices.len();
                mesh_triangles += mesh.triangles.len();
                if mesh.vertices.len() < 3
                    || vertices > MAX_VERTICES
                    || mesh.triangles.is_empty()
                    || mesh_triangles > MAX_MESH_TRIANGLES
                {
                    return Err("Terrain mesh physics counts exceed supported bounds".into());
                }
                if mesh.vertices.iter().any(|point| {
                    let point = DVec3::from_array(point.map(f64::from));
                    !point.is_finite() || point.abs().max_element() > MAX_COMPILE_COORD
                }) {
                    return Err("Terrain mesh physics needs finite Source coordinates".into());
                }
                for triangle in &mesh.triangles {
                    let [a, b, c] = triangle.map(|index| {
                        mesh.vertices
                            .get(index as usize)
                            .map(|point| DVec3::from_array(point.map(f64::from)))
                    });
                    let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                        return Err("Terrain mesh triangle has a missing vertex".into());
                    };
                    if (b - a).cross(c - a).length_squared() < 1e-12 {
                        return Err("Terrain mesh physics has a collapsed triangle".into());
                    }
                }
                continue;
            }
            let fluid = body.surface.is_some();
            let valid = if let Some(surface) = body.surface {
                model.index == 0
                    && matches!(body.contents, contents::WATER | contents::SLIME)
                    && surface.is_finite()
                    && surface.abs() as f64 <= MAX_COMPILE_COORD
            } else {
                WORLD_MASKS.contains(&body.contents)
                    && seen_masks.insert(body.contents)
                    && (model.index == 0 || body.contents == MASK_SOLID)
            };
            if !valid || body.shapes.is_empty() {
                return Err("Physics request has invalid contents groups".into());
            }
            let mut seen_brushes = BTreeSet::new();
            for shape in &body.shapes {
                validate_materials(
                    &shape.materials,
                    shape.planes.len(),
                    request.materials.len(),
                )?;
                if !shape.materials.is_empty() && fluid {
                    return Err("Plane surface mappings require a non-fluid body".into());
                }
                convexes += 1;
                vertices += shape.corners.len();
                if convexes > MAX_CONVEXES
                    || vertices > MAX_VERTICES
                    || !seen_brushes.insert(shape.brush)
                {
                    return Err(
                        "Engine physics exceeds 8,192 convexes or one million corners".into(),
                    );
                }
                topology::validate(shape)?;
                if let Some(surface) = body.surface
                    && shape
                        .corners
                        .iter()
                        .any(|point| f64::from(point[2]) > f64::from(surface) + 0.02)
                {
                    return Err("Fluid hull extends above its surface plane".into());
                }
            }
        }
    }
    if uniform_current.is_some() && controlled_fluids != fluids {
        return Err(
            "Authored liquid current must cover every fluid body without unsupported liquids"
                .into(),
        );
    }
    if uniform_damping.is_some() && damped_fluids != fluids {
        return Err(
            "Authored liquid damping must cover every fluid body without unsupported liquids"
                .into(),
        );
    }
    Ok(())
}

fn worker_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("HAMMERR_PHYSICS_WORKER") {
        return Ok(PathBuf::from(path));
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let directory = executable.parent().ok_or("Cannot locate physics worker")?;
    let directory = if directory.file_name().is_some_and(|name| name == "deps") {
        directory.parent().ok_or("Cannot locate physics worker")?
    } else {
        directory
    };
    let worker = directory.join("hammerr-physics");
    if !worker.is_file() {
        return Err("Engine physics needs hammerr-physics beside the editor/compiler; build with cargo build -p editor -p compiler".into());
    }
    Ok(worker)
}

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Physics worker data exceeds supported bounds".into());
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum LibraryBuild {
    Css25338318,
    Css27426680,
}

fn checked_library(
    path: &Path,
    control: &Control,
) -> Result<(crate::FileIdentity, LibraryBuild), String> {
    let identity = crate::FileIdentity::capture_bounded(path, MAX_LIBRARY_BYTES, control)
        .map_err(|error| error.to_string())?;
    let build = match identity.sha256() {
        Some("2676cdc02be4b4188f7121c201d5f5a681f9c1c7c924fe7f9159cefd5a718277") => LibraryBuild::Css25338318,
        Some("194f893ee7fc054a4bbc85dd677216ffaadb9221c1dd021444cad8cd7132299d") => LibraryBuild::Css27426680,
        _ => return Err("Unverified CS:S vphysics library build; inspect its ABI before enabling engine physics".into()),
    };
    control.checkpoint()?;
    Ok((identity, build))
}

pub fn validate_engine_root(root: &Path, control: &Control) -> Result<(), String> {
    control.checkpoint()?;
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err("Engine physics requires the supported Linux64 CS:S installation".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    if !root.join("cstrike_linux64").is_file() || !root.join("cstrike/gameinfo.txt").is_file() {
        return Err("Engine physics root must be the selected Linux CS:S installation".into());
    }
    let directory = root.join("bin/linux64");
    if !directory.join("libtier0.so").is_file() {
        return Err(
            "Engine physics requires the installed Linux64 CS:S libtier0.so library".into(),
        );
    }
    let library = directory
        .join("vphysics.so")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let (identity, _) = checked_library(&library, control)?;
    identity
        .verify_metadata()
        .map_err(|error| error.to_string())
}

fn execute(
    mut command: Command,
    control: &Control,
    timeout: Duration,
) -> Result<ExitStatus, String> {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        use std::os::unix::process::CommandExt;
        // The child hook only calls async-signal-safe setrlimit.
        unsafe {
            command.pre_exec(native::limits);
        }
    }
    control.checkpoint()?;
    let mut worker = Worker(
        command
            .spawn()
            .map_err(|error| format!("Cannot start physics worker: {error}"))?,
    );
    let started = Instant::now();
    loop {
        control.checkpoint()?;
        if let Some(status) = worker.0.try_wait().map_err(|error| error.to_string())? {
            return Ok(status);
        }
        if started.elapsed() > timeout {
            return Err("Engine physics exceeded its worker time limit".into());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

pub(crate) struct Settings<'a> {
    pub vmf: &'a source_formats::vmf::Vmf,
    pub fs: &'a source_formats::gamefs::GameFs,
    pub engine_root: Option<&'a Path>,
    pub sources: &'a crate::asset_sources::BuildMaterialSources,
}

pub(crate) fn bake(
    map: &Map,
    models: &[emit::Model],
    water: &crate::water::Water,
    settings: Settings<'_>,
    bsp: &mut Bsp,
    report: &mut Report,
    control: &Control,
) -> Result<Stats, String> {
    let request = plan(map, models, water, bsp, report, control, &settings)?;
    let Settings {
        vmf,
        fs,
        engine_root,
        ..
    } = settings;
    let directory = engine_root.unwrap_or(&fs.base_dir).join("bin/linux64");
    if !directory.join("vphysics.so").is_file() {
        return Err(
            "Engine physics requires the installed Linux64 CS:S vphysics.so library".into(),
        );
    }
    let temporary = tempfile::tempdir().map_err(|error| error.to_string())?;
    let input = temporary.path().join("request.json");
    let output = temporary.path().join("physics.bin");
    let log = temporary.path().join("worker.log");
    let failure = temporary.path().join("failure.json");
    let bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_REQUEST_BYTES {
        return Err("Physics request exceeds its 64 MiB limit".into());
    }
    let mut file = std::fs::File::create(&input).map_err(|error| error.to_string())?;
    for chunk in bytes.chunks(64 * 1024) {
        control.checkpoint()?;
        file.write_all(chunk).map_err(|error| error.to_string())?;
    }
    drop(file);
    let log_file = std::fs::File::create(&log).map_err(|error| error.to_string())?;
    let mut command = Command::new(worker_path()?);
    command
        .arg(&directory)
        .arg(&input)
        .arg(&output)
        .arg(&failure)
        .env("LD_LIBRARY_PATH", &directory)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            log_file.try_clone().map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(log_file));
    let status = execute(command, control, WORKER_TIMEOUT)?;
    if !status.success() {
        let log = match read_bounded(&log, 64 * 1024) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).trim().to_owned(),
            Err(error) => format!("bounded worker log unavailable: {error}"),
        };
        let diagnostic = read_bounded(&failure, failure::MAX_FAILURE_BYTES)
            .and_then(|bytes| {
                serde_json::from_slice::<failure::Failure>(&bytes)
                    .map_err(|error| error.to_string())
            })
            .and_then(|failure| failure.diagnostic(vmf, map, models, &request))
            .map_err(|error| format!(
                "Physics worker failed ({status}) without a valid structured failure: {error}; worker log: {log}"
            ))?;
        let message = diagnostic.message.clone();
        report.diagnostics.push(diagnostic);
        return Err(message);
    }
    control.checkpoint()?;
    let bytes = read_bounded(&output, MAX_PHYSICS_BYTES as u64)?;
    let physics =
        PhysicsCollision::parse(&bytes, request.model_count).map_err(|error| error.to_string())?;
    if physics.models.len() != request.models.len()
        || physics
            .models
            .iter()
            .zip(&request.models)
            .any(|(actual, expected)| {
                actual.index != expected.index
                    || actual.solids.len() != expected.bodies.len()
                    || actual
                        .solids
                        .iter()
                        .any(|solid| !matches!(solid.header(), CollisionHeader::Convex { .. }))
            })
    {
        return Err("Physics worker output does not match its requested models and bodies".into());
    }
    let stats = Stats {
        models: physics.models.len(),
        solids: physics.models.iter().map(|model| model.solids.len()).sum(),
        convexes: request
            .models
            .iter()
            .flat_map(|model| &model.bodies)
            .map(|body| body.shapes.len())
            .sum(),
        bytes: bytes.len(),
        fluids: request
            .models
            .iter()
            .flat_map(|model| &model.bodies)
            .filter(|body| body.surface.is_some())
            .count(),
        mesh_triangles: request
            .models
            .iter()
            .flat_map(|model| &model.bodies)
            .filter_map(|body| body.mesh.as_ref())
            .map(|mesh| mesh.triangles.len())
            .sum(),
        surface_properties: request
            .materials
            .iter()
            .map(String::as_str)
            .filter(|_| request.models.iter().any(|model| model.index == 0))
            .chain(
                request
                    .models
                    .iter()
                    .flat_map(|model| &model.bodies)
                    .filter_map(|body| body.surface_property.as_deref()),
            )
            .collect::<BTreeSet<_>>()
            .len(),
    };
    let properties = surface_data::resolve(&request.surface_data)?;
    for (actual, expected) in physics.models.iter().zip(&request.models) {
        if actual.index == 0 {
            world_keys::validate(actual.key_data, expected, &request.materials, control).map_err(
                |error| format!("Physics worker world keys disagree with the request: {error}"),
            )?;
            continue;
        }
        let text = std::str::from_utf8(actual.key_data)
            .map_err(|_| "Physics worker model keys are not UTF-8")?
            .strip_suffix('\0')
            .ok_or("Physics worker model keys need a terminator")?;
        let nodes = source_formats::keyvalues::parse_bounded(text, 2, 64)
            .map_err(|error| error.to_string())?;
        if nodes.len() != expected.bodies.len() {
            return Err("Physics worker mass keys do not match its brush-model bodies".into());
        }
        for (solid, body) in nodes.iter().zip(&expected.bodies) {
            if solid.key != "solid" {
                return Err("Physics worker mass keys require solid blocks".into());
            }
            let fields = solid
                .children()
                .ok_or("Physics worker solid keys require a block")?;
            let field = |key: &str| {
                fields
                    .iter()
                    .find(|field| field.key == key)
                    .and_then(source_formats::keyvalues::Node::as_str)
                    .ok_or_else(|| format!("Physics worker solid is missing {key}"))
            };
            let property = field("surfaceprop")?;
            if let Some(&carrier) = map
                .water_analogs
                .iter()
                .find(|carrier| carrier.entity == models[actual.index].entity)
                && (fields
                    .iter()
                    .filter(|field| field.key.eq_ignore_ascii_case("index"))
                    .count()
                    != 1
                    || field("index")? != "0")
            {
                report.diagnostics.push(crate::water_analog::error(
                    map,
                    carrier,
                    "the ordinary physics solid requires one index-zero key",
                ));
                return Err("Stationary water physics solid index is invalid".into());
            }
            let mass = field("mass")?
                .parse::<f32>()
                .map_err(|_| "Invalid physics worker mass")?;
            let volume = field("volume")?
                .parse::<f32>()
                .map_err(|_| "Invalid physics worker volume")?;
            let expected_mass = properties
                .get(property)
                .ok_or("Physics worker used an undefined mass surface property")?
                .mass(
                    volume,
                    body.mass_area
                        .ok_or("Brush-model mass is missing its area")?,
                )?;
            if body.surface_property.as_deref() != Some(property) || mass != expected_mass {
                return Err(
                    "Physics worker model mass disagrees with the requested material and geometry"
                        .into(),
                );
            }
            let entity = &map.entities[models[actual.index].entity];
            if !moves_by_physics(&entity.classname) {
                continue;
            }
            report.diagnostics.push(Diagnostic::info(
                format!("Brush-model base mass is {mass} kg from {property} density/thickness; runtime massScale and overrides can change it"),
                Some(format!("entity:{}", entity.id)), entity.origin));
        }
    }
    bsp.set_physics(&physics)
        .map_err(|error| error.to_string())?;
    let has_physics_props = models
        .iter()
        .any(|model| moves_by_physics(&map.entities[model.entity].classname));
    if has_physics_props {
        report.diagnostics.push(Diagnostic::info("Engine physics derives brush-model base masses from native material density and thickness using the dominant emitted surface area; runtime massScale and override scripts remain effective. Per-face contact surfaces remain independent", None, None));
    } else {
        report.diagnostics.push(Diagnostic::info("Engine physics compiles checked brush/fluid hulls and world terrain meshes with authored primary and alpha-selected secondary surface properties; broader collision validation remains unfinished", None, None));
    }
    Ok(stats)
}

fn moves_by_physics(class: &str) -> bool {
    ["func_physbox", "func_physbox_multiplayer", "func_pushable"]
        .iter()
        .any(|physics| physics.eq_ignore_ascii_case(class))
}

pub fn run_worker() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if !(3..=4).contains(&args.len()) {
        return Err(
            "usage: hammerr-physics <linux64-library-dir> <request.json> <physics.bin> [failure.json]".into(),
        );
    }
    if let Err(failure) = run_worker_request(&args) {
        if let Some(path) = args.get(3) {
            let bytes = serde_json::to_vec(&failure).map_err(|error| error.to_string())?;
            if bytes.len() as u64 > failure::MAX_FAILURE_BYTES {
                return Err("Physics worker failure exceeds its structured protocol limit".into());
            }
            std::fs::write(path, bytes).map_err(|error| error.to_string())?;
        }
        return Err(failure.message);
    }
    Ok(())
}

fn run_worker_request(args: &[std::ffi::OsString]) -> Result<(), failure::Failure> {
    let request: Request =
        serde_json::from_slice(&read_bounded(Path::new(&args[1]), MAX_REQUEST_BYTES)?)
            .map_err(|error| error.to_string())?;
    validate(&request)?;
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        native::write(&request, Path::new(&args[0]), Path::new(&args[2]))
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    Err("Engine physics currently requires Linux64".into())
}
