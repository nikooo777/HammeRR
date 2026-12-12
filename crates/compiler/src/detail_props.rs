use std::collections::BTreeMap;

use glam::{DQuat, DVec3, EulerRot};
use source_formats::bsp::{Bsp, DetailProp, DetailProps, Leaf, Model, Node, Plane, contents};
use source_formats::gamefs::{GameFs, asset_relative};
use source_formats::vmf::{Entity, Vmf};

use crate::{
    Control, Diagnostic, Report,
    asset_sources::BuildMaterialSources,
    cordons::TerrainSideAliases,
    emit,
    map::{MAX_COMPILE_COORD, Map},
    static_props,
};

mod assets;
mod scatter;
mod shapes;
mod sprites;
mod tint;

pub use assets::{sprite_atlas_texture, validate_sprite_atlas_texture};
pub(crate) use assets::{validate_capture_model_material, validate_capture_model_texture};
pub use scatter::{
    MAX_GENERATED_DETAIL_DICTIONARY_BYTES, generated_detail_dictionary_path,
    parse_generated_detail_dictionary,
};
pub(crate) use sprites::check_native_transform as check_native_sprite_transform;
pub(crate) use tint::Tint;
pub use tint::{GENERATED_DETAIL_LIGHTING_TINT_KEY, validate_generated_detail_lighting_tint};

const MAX_PROPS: usize = 16_384;
const MAX_LEAF_WORK: usize = 4_000_000;

#[derive(Default)]
pub(crate) struct Stats {
    pub props: usize,
    pub models: usize,
    pub sprites: usize,
    pub model_centers: Vec<DVec3>,
    pub lighting_origins: Vec<Option<DVec3>>,
    pub lighting_tints: Vec<Tint>,
}

fn class(entity: &Entity) -> bool {
    entity.classname().is_some_and(|name| {
        ["prop_detail", "detail_prop", "prop_detail_sprite"]
            .iter()
            .any(|class| name.eq_ignore_ascii_case(class))
    })
}

fn record(entity: &Entity) -> Result<DetailProp, String> {
    let sprite = entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("prop_detail_sprite"));
    if entity.solids.iter().any(|solid| !solid.hidden) {
        return Err("Detail props are point entities; remove their brush geometry".into());
    }
    if entity.connections.iter().flatten().next().is_some() {
        return Err("Detail props are client-only and cannot carry entity I/O connections".into());
    }
    for key in [
        "parentname",
        "globalname",
        "target",
        "vscripts",
        "thinkfunction",
    ] {
        if entity
            .properties
            .get(key)
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(format!(
                "Detail props are client-only and cannot honor {key}; remove the runtime behavior"
            ));
        }
    }
    for (key, default) in [
        ("skin", 0.0),
        ("body", 0.0),
        ("modelscale", 1.0),
        ("scale", 1.0),
        ("renderamt", 255.0),
        ("rendermode", 0.0),
        ("renderfx", 0.0),
        ("spawnflags", 0.0),
        ("solid", 0.0),
        ("sway", 0.0),
        ("disableshadows", 0.0),
        ("fademindist", -1.0),
        ("fademaxdist", 0.0),
        ("fadescale", 1.0),
    ] {
        if sprite && matches!(key, "scale" | "sway") {
            continue;
        }
        if let Some(raw) = entity.properties.get(key) {
            let value = raw.parse::<f64>().ok().filter(|value| value.is_finite());
            if value != Some(default) {
                return Err(format!(
                    "Detail props require {key}={default}; this native detail record does not support that override"
                ));
            }
        }
    }
    if source_formats::render_color::rgb(entity.properties.get("rendercolor"))
        .map_err(|error| error.to_string())?
        != [255; 3]
    {
        return Err("Detail rendercolor must be 255 255 255; _detail_lighting_tint controls only baked linear lighting".into());
    }
    let origin = if entity.properties.get("origin").is_some() {
        entity
            .origin()
            .ok_or("Detail prop origin must contain three finite coordinates")?
    } else {
        DVec3::ZERO
    };
    if !origin.is_finite() || origin.abs().max_element() > MAX_COMPILE_COORD {
        return Err("Detail prop origin must fit finite Source coordinates".into());
    }
    let angles = static_props::angles(entity)?;
    let orientation = if sprite {
        0
    } else {
        entity_orientation(entity, "Detail model")?
    };
    let origin = origin.as_vec3();
    let angles = angles.as_vec3();
    Ok(DetailProp {
        origin: origin.to_array(),
        angles: angles.to_array(),
        orientation,
        ..Default::default()
    })
}

fn checked_orientation(value: f64) -> Option<u8> {
    ((0.0..=2.0).contains(&value) && value.fract() == 0.0).then_some(value as u8)
}

fn entity_orientation(entity: &Entity, source: &str) -> Result<u8, String> {
    entity
        .properties
        .get("detailOrientation")
        .unwrap_or("0")
        .parse::<f64>()
        .ok()
        .and_then(checked_orientation)
        .ok_or_else(|| format!("{source} detailOrientation must be an integer within 0–2"))
}

struct Pending {
    prop: DetailProp,
    lighting_origin: Option<DVec3>,
    lighting_tint: Tint,
}

struct Builder<'a> {
    fs: &'a GameFs,
    sources: &'a BuildMaterialSources,
    nodes: Vec<Node>,
    planes: Vec<Plane>,
    leaves: Vec<Leaf>,
    head: i32,
    props: DetailProps,
    pending: Vec<Pending>,
    models: BTreeMap<String, (u16, assets::ModelBounds)>,
    sprites: BTreeMap<[u32; 8], u16>,
    sprite_material: String,
    sprite_atlas_size: Option<[u32; 2]>,
    validator: assets::ModelValidator<'a>,
    work: usize,
}

impl<'a> Builder<'a> {
    fn new(
        fs: &'a GameFs,
        sources: &'a BuildMaterialSources,
        bsp: &Bsp,
        vmf: &Vmf,
    ) -> Result<Self, String> {
        Ok(Self {
            fs,
            sources,
            nodes: bsp.records::<Node>().map_err(|error| error.to_string())?,
            planes: bsp.records::<Plane>().map_err(|error| error.to_string())?,
            leaves: bsp.records::<Leaf>().map_err(|error| error.to_string())?,
            head: bsp
                .records::<Model>()
                .map_err(|error| error.to_string())?
                .first()
                .ok_or("Detail model props require a world model")?
                .head_node,
            props: DetailProps::default(),
            pending: Vec::new(),
            models: BTreeMap::new(),
            sprites: BTreeMap::new(),
            sprite_material: DetailProps::sprite_material_name(
                vmf.world.properties.get("detailmaterial"),
            )
            .to_owned(),
            sprite_atlas_size: None,
            validator: assets::ModelValidator::new(sources),
            work: 0,
        })
    }

    fn model(
        &mut self,
        raw: &str,
        control: &Control,
    ) -> Result<(u16, assets::ModelBounds), String> {
        let path = asset_relative(raw).map_err(|error| error.to_string())?;
        if !path.starts_with("models/") || !path.ends_with(".mdl") {
            return Err("Detail model must name a models/*.mdl asset".into());
        }
        if let Some(&entry) = self.models.get(&path) {
            return Ok(entry);
        }
        if self.models.len() >= source_formats::bsp::MAX_DETAIL_PROP_MODELS {
            return Err("Detail model dictionary exceeds the 1024-model build budget".into());
        }
        let name = DetailProps::model_record(&path).map_err(|error| error.to_string())?;
        let bounds = self.validator.bounds(self.fs, &path, control)?;
        let entry = (self.props.models.len() as u16, bounds);
        self.models.insert(path, entry);
        self.props.models.push(name);
        Ok(entry)
    }

    fn add(
        &mut self,
        path: &str,
        mut prop: DetailProp,
        leaf_point: DVec3,
        lighting_origin: Option<DVec3>,
        lighting_tint: Tint,
        control: &Control,
    ) -> Result<(), String> {
        if self.pending.len() >= MAX_PROPS {
            return Err("Detail model props exceed the 16,384-object build budget".into());
        }
        let (model, bounds) = self.model(path, control)?;
        let origin = DVec3::from_array(prop.origin.map(f64::from));
        let angles = DVec3::from_array(prop.angles.map(f64::from));
        if !origin.is_finite()
            || origin.abs().max_element() > MAX_COMPILE_COORD
            || !angles.is_finite()
            || !leaf_point.is_finite()
        {
            return Err("Detail model transforms must fit finite Source coordinates".into());
        }
        let radians = angles.map(f64::to_radians);
        let rotation = DQuat::from_euler(EulerRot::ZYX, radians.y, radians.x, radians.z);
        bounds.check_transform(&prop, origin, rotation)?;
        prop.model = model;
        self.add_record(prop, leaf_point, lighting_origin, lighting_tint, control)
    }

    fn add_sprite(
        &mut self,
        sprite: source_formats::bsp::DetailSprite,
        mut prop: DetailProp,
        leaf_point: DVec3,
        lighting_tint: Tint,
        control: &Control,
    ) -> Result<(), String> {
        sprites::check_prop_bounds(sprite, &prop)?;
        let key = sprites::key(sprite);
        let index = if let Some(&index) = self.sprites.get(&key) {
            index
        } else {
            if self.sprites.len() >= sprites::MAX_SPRITES {
                return Err("Detail sprite dictionary exceeds its 4096-entry build budget".into());
            }
            let size = match self.sprite_atlas_size {
                Some(size) => size,
                None => *self.sprite_atlas_size.insert(self.validator.sprite_atlas(
                    self.fs,
                    &self.sprite_material,
                    control,
                )?),
            };
            sprite
                .for_atlas(size)
                .map_err(|error| format!("{}: {error}", self.sprite_material))?;
            let index = self.props.sprites.len() as u16;
            self.sprites.insert(key, index);
            self.props.sprites.push(sprite);
            index
        };
        prop.model = index;
        self.add_record(prop, leaf_point, None, lighting_tint, control)
    }

    fn add_record(
        &mut self,
        mut prop: DetailProp,
        leaf_point: DVec3,
        lighting_origin: Option<DVec3>,
        lighting_tint: Tint,
        control: &Control,
    ) -> Result<(), String> {
        if self.pending.len() >= MAX_PROPS {
            return Err("Detail model props exceed the 16,384-object build budget".into());
        }
        if !leaf_point.is_finite()
            || prop
                .origin
                .into_iter()
                .chain(prop.angles)
                .any(|value| !value.is_finite())
        {
            return Err("Detail prop transforms and leaf samples must remain finite".into());
        }
        let mut cursor = self.head;
        while cursor >= 0 {
            control.checkpoint()?;
            self.work += 1;
            if self.work > MAX_LEAF_WORK {
                return Err("Detail-prop leaf traversal exceeds four million steps".into());
            }
            let node = self
                .nodes
                .get(cursor as usize)
                .ok_or("Invalid detail-prop BSP node")?;
            let plane = self
                .planes
                .get(node.plane as usize)
                .ok_or("Invalid detail-prop BSP plane")?;
            let distance = DVec3::from_array(plane.normal.map(f64::from)).dot(leaf_point)
                - f64::from(plane.dist);
            cursor = node.children[usize::from(distance < 0.0)];
        }
        let leaf =
            usize::try_from(-i64::from(cursor) - 1).map_err(|_| "Invalid detail-prop leaf")?;
        let info = self
            .leaves
            .get(leaf)
            .ok_or("Invalid detail-prop BSP leaf")?;
        if info.contents & contents::SOLID != 0 || info.cluster < 0 {
            return Err("Detail model origin must lie in an open visible world leaf".into());
        }
        prop.leaf = u16::try_from(leaf)
            .map_err(|_| "Detail model leaf exceeds the native unsigned short")?;
        prop.lighting = lighting_tint.fullbright()?;
        self.pending.push(Pending {
            prop,
            lighting_origin,
            lighting_tint,
        });
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bake(
    vmf: &Vmf,
    fs: &GameFs,
    sources: &BuildMaterialSources,
    map: &Map,
    models: &[emit::Model],
    terrain_side_aliases: &[TerrainSideAliases],
    bsp: &mut Bsp,
    report: &mut Report,
    control: &Control,
) -> Result<Stats, String> {
    let generated_tint = match Tint::from_world(vmf) {
        Ok(tint) => tint,
        Err(message) => {
            report.diagnostics.push(Diagnostic::error(
                message,
                Some(format!("entity:{}", vmf.world.id)),
                None,
            ));
            return Ok(Stats::default());
        }
    };
    let entities = vmf
        .entities
        .iter()
        .filter(|entity| !entity.hidden && class(entity))
        .take(MAX_PROPS + 1)
        .collect::<Vec<_>>();
    if entities.is_empty() && !scatter::requested(map, models) {
        return Ok(Stats::default());
    }
    if entities.len() > MAX_PROPS {
        return Err("Detail model props exceed the 16,384-object build budget".into());
    }
    let mut builder = Builder::new(fs, sources, bsp, vmf)?;
    let lighting = crate::lighting_origins::Origins::new(
        vmf,
        entities
            .iter()
            .copied()
            .filter(|entity| {
                !entity
                    .classname()
                    .is_some_and(|name| name.eq_ignore_ascii_case("prop_detail_sprite"))
            })
            .filter_map(|entity| entity.properties.get("lightingorigin")),
        control,
    )?;
    for entity in entities {
        control.checkpoint()?;
        let result: Result<(), String> = (|| {
            let mut prop = record(entity)?;
            let lighting_tint = Tint::from_entity(entity)?;
            let point = DVec3::from_array(prop.origin.map(f64::from));
            if entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case("prop_detail_sprite"))
            {
                if entity
                    .properties
                    .get("lightingorigin")
                    .is_some_and(|name| !name.trim().is_empty())
                {
                    return Err("Explicit detail sprites do not support named lightingorigin; this override is model-only".into());
                }
                let sprite = sprites::explicit(entity, &mut prop)?;
                return builder.add_sprite(sprite, prop, point, lighting_tint, control);
            }
            let lighting_origin = lighting.resolve(
                entity
                    .properties
                    .get("lightingorigin")
                    .filter(|name| !name.trim().is_empty()),
            )?;
            builder.add(
                entity.properties.get("model").unwrap_or(""),
                prop,
                point,
                lighting_origin,
                lighting_tint,
                control,
            )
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
    scatter::bake(
        vmf,
        map,
        models,
        terrain_side_aliases,
        &mut builder,
        generated_tint,
        report,
        control,
    )?;
    if report.has_errors() {
        return Ok(Stats::default());
    }
    builder.pending.sort_by_key(|entry| entry.prop.leaf);
    let mut lighting_origins = Vec::with_capacity(builder.pending.len());
    let mut lighting_tints = Vec::with_capacity(builder.pending.len());
    for entry in builder.pending {
        control.checkpoint()?;
        builder.props.props.push(entry.prop);
        lighting_origins.push(entry.lighting_origin);
        lighting_tints.push(entry.lighting_tint);
    }
    if !builder.props.props.is_empty() {
        bsp.set_detail_props(&builder.props)
            .map_err(|error| error.to_string())?;
        report.diagnostics.push(Diagnostic::warning("Detail props are non-colliding client-only models, plain sprites and cross/tri shapes; Fullbright uses unbaked white lighting unless a baked lighting tint is set, while lit builds bake direct, ambient and style colors; bounds cover rest geometry, while shape sway and avoidance depend on client settings", None, None));
    }
    let mut model_centers = vec![DVec3::ZERO; builder.props.models.len()];
    for &(index, bounds) in builder.models.values() {
        control.checkpoint()?;
        model_centers[usize::from(index)] = bounds.lighting_center();
    }
    Ok(Stats {
        props: builder.props.props.len(),
        models: builder.props.models.len(),
        sprites: builder.props.sprites.len(),
        model_centers,
        lighting_origins,
        lighting_tints,
    })
}
