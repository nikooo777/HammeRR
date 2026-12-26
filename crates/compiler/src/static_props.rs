use std::collections::BTreeMap;

use glam::{DQuat, DVec3};
use source_formats::bsp::{self, Bsp, Leaf, Model, Node, Plane, StaticProp, StaticProps, contents};
use source_formats::gamefs::GameFs;
use source_formats::mdl::ModelHeader;
use source_formats::vmf::{Entity, Vmf, parse_vec3};

use crate::{Control, Diagnostic, Report, map::MAX_COMPILE_COORD};

const MAX_LEAF_WORK: usize = 16_000_000;
const LEAF_BIAS: f64 = 0.01;

mod leaf_box;

#[derive(Default)]
pub(crate) struct Stats {
    pub props: usize,
    pub models: usize,
    pub leaf_refs: usize,
    pub sources: Vec<usize>,
    pub source_guard: Option<crate::asset_sources::AssetSourceGuard>,
    pub source_owner: Option<crate::asset_sources::BuildMaterialSources>,
}

struct ModelAsset {
    index: u16,
    header: ModelHeader,
    collision: Option<bool>,
    meshes: Vec<leaf_box::Mesh>,
}

fn number(entity: &Entity, key: &str, default: f32) -> Result<f32, String> {
    entity.properties.unique(key)?.map_or(Ok(default), |raw| {
        raw.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{key} must be a finite number"))
    })
}

fn integer(entity: &Entity, key: &str, default: i32) -> Result<i32, String> {
    entity.properties.unique(key)?.map_or(Ok(default), |raw| {
        raw.parse().map_err(|_| format!("{key} must be an integer"))
    })
}

pub(crate) fn skin(entity: &Entity) -> Result<i32, String> {
    integer(entity, "skin", 0)
}

pub fn lightmap_value(key: &str, value: &str) -> Result<u32, String> {
    match key {
        "generatelightmaps" => match value {
            "0" => Ok(0),
            "1" => Ok(1),
            _ => Err("generatelightmaps must be 0 or 1".into()),
        },
        "lightmapresolutionx" | "lightmapresolutiony" => value
            .parse::<u32>()
            .ok()
            .filter(|size| source_formats::ppl::SIDES.contains(size))
            .ok_or_else(|| format!("Set {key} to a power of two from 4 through 512")),
        _ => Err(format!("Unknown static-prop lightmap key {key}")),
    }
}

pub(crate) fn lightmap_size(entity: &Entity) -> Result<Option<[u32; 2]>, String> {
    let value = |key: &str| {
        entity
            .properties
            .unique(key)?
            .map(|raw| lightmap_value(key, raw))
            .transpose()
    };
    if value("generatelightmaps")? != Some(1) {
        return Ok(None);
    }
    if integer(entity, "disablevertexlighting", 0)? != 0 {
        return Err("Set disablevertexlighting to 0 to bake a prop lightmap".into());
    }
    let side = |key: &str| value(key)?.ok_or_else(|| format!("Set {key} to bake a prop lightmap"));
    Ok(Some([
        side("lightmapresolutionx")?,
        side("lightmapresolutiony")?,
    ]))
}

pub(crate) struct Visibility {
    fade_min: f32,
    fade_max: f32,
    fade_scale: f32,
    flags: u32,
    dx_levels: [u16; 2],
}

pub(crate) fn visibility(entity: &Entity) -> Result<Visibility, String> {
    let mut fade_min = number(entity, "fademindist", -1.0)?;
    let fade_max = number(entity, "fademaxdist", 0.0)?;
    let fade_scale = number(entity, "fadescale", 1.0)?;
    if fade_scale < 0.0 || fade_max < 0.0 {
        return Err("fade scale and end distance must be nonnegative".into());
    }
    let mut flags = 0;
    if fade_max > 0.0 {
        flags |= 1;
        if fade_min < 0.0 {
            fade_min = fade_max;
        }
    } else {
        fade_min = 0.0;
    }
    match integer(entity, "screenspacefade", 0)? {
        0 => {}
        1 => flags |= 32,
        _ => return Err("screenspacefade must be 0 or 1".into()),
    }
    let mut dx_levels = [0; 2];
    for (index, key) in ["mindxlevel", "maxdxlevel"].into_iter().enumerate() {
        dx_levels[index] = u16::try_from(integer(entity, key, 0)?)
            .map_err(|_| format!("{key} must fit an unsigned native short"))?;
    }
    if dx_levels[1] != 0 && dx_levels[0] > dx_levels[1] {
        return Err("minimum DX level exceeds maximum DX level".into());
    }
    Ok(Visibility {
        fade_min,
        fade_max,
        fade_scale,
        flags,
        dx_levels,
    })
}

pub(crate) fn validate_bounds(
    header: ModelHeader,
    origin: DVec3,
    rotation: DQuat,
) -> Result<(), String> {
    let mins = DVec3::from_array(header.render_mins.map(f64::from))
        .min(DVec3::from_array(header.hull_mins.map(f64::from)));
    let maxs = DVec3::from_array(header.render_maxs.map(f64::from))
        .max(DVec3::from_array(header.hull_maxs.map(f64::from)));
    for corner in 0..8 {
        let local = DVec3::from_array(std::array::from_fn(|axis| {
            if corner & (1 << axis) == 0 {
                mins[axis]
            } else {
                maxs[axis]
            }
        }));
        let point = origin + rotation * local;
        if !point.is_finite() || point.abs().max_element() > MAX_COMPILE_COORD {
            return Err(format!(
                "transformed model bounds must fit ±{MAX_COMPILE_COORD} units"
            ));
        }
    }
    Ok(())
}

struct Space {
    nodes: Vec<Node>,
    planes: Vec<Plane>,
    leaves: Vec<Leaf>,
    head: i32,
    work: usize,
    clipped_points: usize,
}

impl Space {
    fn new(bsp: &Bsp) -> Result<Self, String> {
        let models = bsp.records::<Model>().map_err(|e| e.to_string())?;
        Ok(Self {
            nodes: bsp.records().map_err(|e| e.to_string())?,
            planes: bsp.records().map_err(|e| e.to_string())?,
            leaves: bsp.records().map_err(|e| e.to_string())?,
            head: models.first().ok_or("world model is missing")?.head_node,
            work: 0,
            clipped_points: 0,
        })
    }
}

pub fn model_path(entity: &Entity) -> Result<String, String> {
    let path = entity
        .properties
        .unique("model")?
        .ok_or("Missing model path")?;
    source_formats::mdl::model_path(path)
}

pub(crate) fn origin(entity: &Entity) -> Result<DVec3, String> {
    match entity.properties.unique("origin")? {
        Some(raw) => parse_vec3(raw)
            .filter(|point| point.is_finite())
            .ok_or_else(|| "origin must contain three finite coordinates".into()),
        None => Ok(DVec3::ZERO),
    }
}

pub fn authored(entity: &Entity, header: ModelHeader) -> Result<StaticProp, String> {
    if !header.is_static_prop() {
        return Err("Model was not compiled with $staticprop".into());
    }
    if entity.solids.iter().any(|solid| !solid.hidden) {
        return Err("prop_static is a point entity; remove its brush geometry".into());
    }
    if entity.connections.iter().flatten().next().is_some() {
        return Err("prop_static cannot carry entity I/O connections".into());
    }
    if entity
        .properties
        .unique("parentname")?
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("Clear parentname because prop_static cannot be parented".into());
    }
    let origin = origin(entity)?;
    let angles = map_core::query::native_model_angles(entity)?;
    let solid = integer(entity, "solid", 6)?;
    if ![0, 2, 6].contains(&solid) {
        return Err("solid must be 0 (none), 2 (bounding box) or 6 (VPhysics)".into());
    }
    let skin = skin(entity)?;
    if skin < 0 || skin as usize >= header.skins {
        return Err(format!(
            "skin must be from 0 to {} for this model",
            header.skins - 1
        ));
    }
    let visibility = visibility(entity)?;
    let mut prop = StaticProp {
        origin: origin.to_array().map(|v| v as f32),
        angles: angles.to_array().map(|v| v as f32),
        solid: solid as u8,
        skin,
        fade_min: visibility.fade_min,
        fade_max: visibility.fade_max,
        fade_scale: visibility.fade_scale,
        flags: visibility.flags,
        dx_levels: visibility.dx_levels,
        ..Default::default()
    };
    for (key, bit) in [
        ("ignorenormals", 8),
        ("disableshadows", 16),
        ("disablevertexlighting", 64),
        ("disableselfshadowing", 128),
    ] {
        match integer(entity, key, 0)? {
            0 => {}
            1 => prop.flags |= bit,
            _ => return Err(format!("{key} must be 0 or 1")),
        }
    }
    source_formats::model_scale::scale(entity)?;
    lightmap_size(entity)?;
    if integer(entity, "body", 0)? != 0 {
        return Err("Static props require body 0; use prop_dynamic for bodygroups".into());
    }
    source_formats::render_color::model_tint(entity)?;
    source_formats::render_color::appearance(entity)?;
    Ok(prop)
}

pub fn checked_transform(prop: &StaticProp, header: ModelHeader) -> Result<glam::DAffine3, String> {
    let transform = prop.transform().map_err(|error| error.to_string())?;
    validate_bounds(
        header,
        transform.translation,
        DQuat::from_mat3(&transform.matrix3),
    )?;
    Ok(transform)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bake(
    vmf: &Vmf,
    fs: &GameFs,
    bsp: &mut Bsp,
    report: &mut Report,
    control: &Control,
    mut source_reads: Option<&mut crate::lighting::asset_tracking::SourceReads>,
    instance_metadata: &crate::instances::StaticPropMetadata<'_>,
    retained_sources: Option<&crate::asset_sources::BuildMaterialSources>,
    bake_static_prop_vertices: bool,
) -> Result<Stats, String> {
    let mut props = StaticProps {
        version: 6,
        models: Vec::new(),
        leaves: Vec::new(),
        props: Vec::new(),
    };
    let mut models = BTreeMap::<String, ModelAsset>::new();
    let mut sources = Vec::new();
    let entities: Vec<_> = vmf
        .entities
        .iter()
        .filter(|entity| {
            !entity.hidden
                && entity
                    .classname()
                    .is_some_and(|class| class.eq_ignore_ascii_case("prop_static"))
        })
        .take(bsp::MAX_STATIC_PROPS + 1)
        .collect();
    if entities.len() > bsp::MAX_STATIC_PROPS {
        return Err("Static-prop count exceeds the native limit".into());
    }
    if entities.is_empty() {
        return Ok(Stats::default());
    }
    let source_owner = retained_sources
        .cloned()
        .unwrap_or_else(crate::asset_sources::BuildMaterialSources::without_retained_payloads);
    let maximum_asset_bytes = retained_sources.map(|_| bsp::PakLimits::default().max_entry_bytes);
    let lighting = crate::lighting_origins::Origins::new(
        vmf,
        entities
            .iter()
            .copied()
            .filter_map(|entity| entity.properties.get("lightingorigin")),
        control,
    )?;
    let mut space = Space::new(bsp)?;
    for entity in entities {
        control.checkpoint()?;
        let result = (|| {
            if props.props.len() >= bsp::MAX_STATIC_PROPS {
                return Err("Static-prop count exceeds the native limit".into());
            }
            if !bake_static_prop_vertices && lightmap_size(entity)?.is_some() {
                return Err(
                    "Enable Bake static-prop vertex lighting in Compile to bake a prop lightmap"
                        .into(),
                );
            }
            let path = model_path(entity)?;
            if !models.contains_key(&path) {
                if models.len() >= bsp::MAX_STATIC_PROP_MODELS {
                    return Err("Static-prop model dictionary exceeds the native limit".into());
                }
                let name = StaticProps::model_record(&path).map_err(|e| e.to_string())?;
                let maximum = maximum_asset_bytes
                    .unwrap_or(source_formats::mdl::MAX_MODEL_BYTES)
                    .min(source_formats::mdl::MAX_MODEL_BYTES);
                let mut read = |path: &str| {
                    let limit = match source_reads.as_deref() {
                        Some(reads) => {
                            reads.read_limit(path, maximum).map_err(|e| e.to_string())?
                        }
                        None => maximum,
                    };
                    let data = source_owner
                        .read_asset(fs, path, limit)
                        .map_err(|e| format!("{path}: {e}"))?;
                    if let Some(reads) = &mut source_reads {
                        reads
                            .record(path, data.as_ref().map(|asset| asset.bytes()))
                            .map_err(|e| e.to_string())?;
                    }
                    data.ok_or_else(|| format!("Static-prop asset {path} was not found"))
                };
                let data = read(&path)?;
                let vvd_path = format!("{}.vvd", &path[..path.len() - 4]);
                let vvd = read(&vvd_path)?;
                let (header, points) = source_formats::model::Model::static_mesh_points(
                    data.bytes(),
                    vvd.bytes(),
                    &mut || control.checkpoint().map_err(std::io::Error::other),
                )
                .map_err(|e| format!("{path} and {vvd_path}: {e}"))?;
                let meshes = space.meshes(points, control)?;
                let index = props.models.len() as u16;
                props.models.push(name);
                models.insert(
                    path.clone(),
                    ModelAsset {
                        index,
                        header,
                        meshes,
                        collision: None,
                    },
                );
            }
            let asset = models.get_mut(&path).unwrap();
            if let Some(poses) = instance_metadata
                .poses
                .and_then(|poses| poses.get(&entity.id))
            {
                crate::instances::StaticPropPose::validate_all(poses, asset.header, control)
                    .map_err(|error| format!("Static child prop {error}"))?;
            }
            let binding = instance_metadata
                .lighting_origins
                .and_then(|bindings| bindings.get(&entity.id));
            let mut prop = authored(entity, asset.header)?;
            if let Some(point) = lighting
                .resolve_with_binding(entity.properties.unique("lightingorigin")?, binding)?
            {
                prop.flags |= 2;
                prop.lighting_origin = point.to_array().map(|v| v as f32);
            }
            if prop.solid == 6 {
                if asset.collision.is_none() {
                    let phy_path = format!("{}.phy", &path[..path.len() - 4]);
                    asset.collision = Some(
                        match source_owner
                            .read_asset(
                                fs,
                                &phy_path,
                                maximum_asset_bytes
                                    .unwrap_or(bsp::MAX_PHYSICS_BYTES)
                                    .min(bsp::MAX_PHYSICS_BYTES),
                            )
                            .map_err(|e| format!("{phy_path}: {e}"))?
                        {
                            Some(bytes) => {
                                source_formats::mdl::validate_physics(
                                    bytes.bytes(),
                                    asset.header.checksum,
                                )
                                .map_err(|e| format!("{phy_path}: {e}"))?;
                                true
                            }
                            None => false,
                        },
                    );
                }
                if asset.collision != Some(true) {
                    return Err(format!(
                        "{path} needs its .phy collision asset for VPhysics"
                    ));
                }
            }
            let transform = checked_transform(&prop, asset.header)?;
            let leaves = space.prop_leaves(&asset.meshes, transform, control)?;
            if props.leaves.len() + leaves.len() > bsp::MAX_STATIC_PROP_LEAVES {
                return Err("Static-prop leaf table exceeds the native limit".into());
            }
            prop.model = asset.index;
            prop.first_leaf = props.leaves.len() as u16;
            prop.leaf_count = leaves.len() as u16;
            props.leaves.extend(leaves);
            props.props.push(prop);
            sources.push(entity.id as usize);
            Ok(())
        })();
        if let Err(message) = result {
            control.checkpoint()?;
            report.diagnostics.push(Diagnostic::error(
                message,
                Some(format!("entity:{}", entity.id)),
                entity.origin(),
            ));
        }
    }
    if report.has_errors() {
        return Ok(Stats::default());
    }
    let source_guard = source_owner
        .source_guard(fs, control)
        .map_err(|error| error.to_string())?;
    bsp.set_static_props(&props).map_err(|e| e.to_string())?;
    Ok(Stats {
        props: props.props.len(),
        models: props.models.len(),
        leaf_refs: props.leaves.len(),
        sources,
        source_guard: Some(source_guard),
        source_owner: Some(source_owner),
    })
}
