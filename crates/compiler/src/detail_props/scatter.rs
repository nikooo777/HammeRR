use std::collections::{BTreeMap, BTreeSet};

use glam::{DMat3, DQuat, DVec3, EulerRot};
use source_formats::bsp::{DetailProp, contents};
use source_formats::gamefs::asset_relative;
use source_formats::keyvalues::{self, Node};
use source_formats::vmf::Vmf;

use super::{Builder, Tint, checked_orientation, sprites, tint};
use crate::{
    Control, Diagnostic, Report, cordons::TerrainSideAliases, emit, faces::Face, map::Map,
};

mod terrain;

pub const MAX_GENERATED_DETAIL_DICTIONARY_BYTES: usize = 2 * 1024 * 1024;
const MAX_DICTIONARY_NODES: usize = 32_768;
const MAX_SAMPLES: usize = 65_536;
const MAX_TERRAIN_WORK: usize = 4_000_000;
const DENSITY_AREA: f64 = 1_000_000.0;
const LEAF_BIAS: f64 = 0.03125;
const SPRITE_SCALE_SEED: u32 = 0x9e37_79b9;

struct Model {
    asset: Asset,
    lighting_tint: Tint,
    amount: f64,
    min_cos: f64,
    max_cos: f64,
    upright: bool,
}

enum Asset {
    Model { path: String, orientation: u8 },
    Sprite(sprites::Definition),
}

struct Group {
    alpha: f64,
    models: Vec<Model>,
    error: Option<String>,
}

impl Group {
    fn models(&self) -> Result<&[Model], String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(&self.models)
    }
}

struct Definition {
    density: f64,
    groups: Vec<Group>,
}

impl Definition {
    fn samples(&self, area: f64, budget: &mut Budget) -> Result<usize, String> {
        budget.samples((area * self.density / DENSITY_AREA).floor())
    }

    fn flat_models(&self) -> Result<&[Model], String> {
        self.groups
            .last()
            .expect("validated detail groups")
            .models()
    }

    fn selected_models(&self, alpha: f64, random: &mut Random) -> Result<&[Model], String> {
        let upper = self
            .groups
            .partition_point(|group| group.alpha <= alpha)
            .max(1);
        let start = (upper - 1).min(self.groups.len() - 1);
        let end = (start + 1).min(self.groups.len() - 1);
        if start == end {
            return self.groups[start].models();
        }
        let chance = (alpha - self.groups[start].alpha)
            / (self.groups[end].alpha - self.groups[start].alpha);
        let selected = if random.unit() > chance { start } else { end };
        self.groups[selected].models()
    }
}

#[derive(Default)]
struct Budget {
    samples: usize,
    terrain_work: usize,
}

impl Budget {
    fn samples(&mut self, count: f64) -> Result<usize, String> {
        if !count.is_finite() || count > MAX_SAMPLES.saturating_sub(self.samples) as f64 {
            return Err("Material detail scattering exceeds its 65,536-sample build budget".into());
        }
        self.samples += count as usize;
        Ok(count as usize)
    }

    fn terrain_work(&mut self, count: usize, control: &Control) -> Result<(), String> {
        control.checkpoint()?;
        self.terrain_work = self
            .terrain_work
            .checked_add(count)
            .filter(|&work| work <= MAX_TERRAIN_WORK)
            .ok_or("Terrain detail scattering exceeds its four-million-step lookup budget")?;
        Ok(())
    }
}

fn selected_model(models: &[Model], choice: f64) -> Option<&Model> {
    models.get(models.partition_point(|model| model.amount <= choice))
}

pub(super) fn value<'a>(nodes: &'a [Node], key: &str) -> Result<Option<&'a str>, String> {
    let mut found = nodes
        .iter()
        .filter(|node| node.key.eq_ignore_ascii_case(key));
    let Some(node) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(format!("Detail dictionary repeats {key}"));
    }
    node.as_str()
        .map(Some)
        .ok_or_else(|| format!("Detail dictionary {key} must be a value"))
}

pub(super) fn number(
    nodes: &[Node],
    key: &str,
    default: f64,
    min: f64,
    max: f64,
) -> Result<f64, String> {
    let Some(raw) = value(nodes, key)? else {
        return Ok(default);
    };
    raw.trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && (min..=max).contains(number))
        .ok_or_else(|| format!("Detail dictionary {key} must be finite and within {min}–{max}"))
}

pub(super) fn orientation(nodes: &[Node]) -> Result<u8, String> {
    checked_orientation(number(nodes, "detailOrientation", 0.0, 0.0, 2.0)?)
        .ok_or_else(|| "Detail dictionary detailOrientation must be an integer within 0–2".into())
}

fn model(nodes: &[Node], lighting_tint: Tint) -> Result<Model, String> {
    let sprite = value(nodes, "sprite")?.is_some();
    for node in nodes {
        if ![
            "model",
            "amount",
            "upright",
            "minangle",
            "maxangle",
            "detailorientation",
            "sprite",
            "spritesize",
            "spriterandomscale",
            "sprite_shape",
            "shape_angle",
            "shape_size",
            "sway",
            tint::KEY,
        ]
        .iter()
        .any(|key| node.key.eq_ignore_ascii_case(key))
        {
            return Err(format!(
                "Detail dictionary field {} is unsupported; material scattering supports models, plain sprites and cross/tri shapes",
                node.key
            ));
        }
    }
    let lighting_tint = lighting_tint.with_dictionary_override(value(nodes, tint::KEY)?)?;
    let asset = if sprite {
        if value(nodes, "model")?.is_some() {
            return Err("Detail dictionary entry must select exactly one model or sprite".into());
        }
        Asset::Sprite(sprites::Definition::parse(nodes)?)
    } else {
        if ["sprite_shape", "shape_angle", "shape_size", "sway"]
            .into_iter()
            .any(|key| nodes.iter().any(|node| node.key.eq_ignore_ascii_case(key)))
        {
            return Err("Detail sprite shape and sway fields require a sprite entry".into());
        }
        if value(nodes, "spritesize")?.is_some() || value(nodes, "spriterandomscale")?.is_some() {
            return Err("Detail sprite size and random scale require a sprite entry".into());
        }
        let path = asset_relative(
            value(nodes, "model")?.ok_or("Detail dictionary entry requires a model or sprite")?,
        )
        .map_err(|error| error.to_string())?;
        if !path.starts_with("models/") || !path.ends_with(".mdl") {
            return Err("Detail dictionary model must name a models/*.mdl asset".into());
        }
        let orientation = orientation(nodes)?;
        Asset::Model { path, orientation }
    };
    let upright = number(nodes, "upright", 0.0, 0.0, 1.0)?;
    if upright != 0.0 && upright != 1.0 {
        return Err("Detail dictionary upright must be 0 or 1".into());
    }
    let min_cos = number(nodes, "minAngle", 180.0, 0.0, 180.0)?
        .to_radians()
        .cos();
    let max_cos = number(nodes, "maxAngle", 180.0, 0.0, 180.0)?
        .to_radians()
        .cos();
    Ok(Model {
        asset,
        lighting_tint,
        amount: number(nodes, "amount", 1.0, 0.0, DENSITY_AREA)?,
        min_cos: min_cos.max(max_cos),
        max_cos,
        upright: upright == 1.0,
    })
}

fn definition(nodes: &[Node], lighting_tint: Tint) -> Result<Definition, String> {
    let lighting_tint = lighting_tint.with_dictionary_override(value(nodes, tint::KEY)?)?;
    let density = number(nodes, "density", 0.0, 0.0, DENSITY_AREA)?;
    let mut groups = Vec::new();
    for node in nodes {
        let Some(children) = node.children() else {
            if !node.key.eq_ignore_ascii_case("density")
                && !node.key.eq_ignore_ascii_case(tint::KEY)
            {
                return Err(format!("Unsupported detail type field {}", node.key));
            }
            continue;
        };
        let alpha = number(children, "alpha", 1.0, 0.0, 1.0)?;
        let group_tint =
            value(children, tint::KEY).and_then(|raw| lighting_tint.with_dictionary_override(raw));
        let mut models = Vec::new();
        let mut error = None;
        let group_tint = match group_tint {
            Ok(tint) => tint,
            Err(message) => {
                groups.push(Group {
                    alpha,
                    models,
                    error: Some(format!("Detail group {}: {message}", node.key)),
                });
                continue;
            }
        };
        let mut total = 0.0;
        for entry in children {
            if let Some(fields) = entry.children() {
                match model(fields, group_tint) {
                    Ok(mut parsed) => {
                        total += parsed.amount;
                        parsed.amount = total;
                        models.push(parsed);
                    }
                    Err(message) => {
                        error.get_or_insert(message);
                    }
                }
            } else if !entry.key.eq_ignore_ascii_case("alpha")
                && !entry.key.eq_ignore_ascii_case(tint::KEY)
            {
                error
                    .get_or_insert_with(|| format!("Unsupported detail group field {}", entry.key));
            }
        }
        if total > 1.0 {
            for model in &mut models {
                model.amount /= total;
            }
        }
        groups.push(Group {
            alpha,
            models,
            error,
        });
    }
    groups.sort_by(|left, right| left.alpha.total_cmp(&right.alpha));
    if groups.is_empty() {
        return Err("Detail type must contain a model group".into());
    }
    if groups.windows(2).any(|pair| pair[0].alpha == pair[1].alpha) {
        return Err("Detail dictionary group alpha values must be distinct".into());
    }
    Ok(Definition { density, groups })
}

fn detail_type<'a>(map: &'a Map, face: &Face) -> Option<&'a str> {
    let info = &map.texinfos.infos[face.texinfo];
    map.materials
        .get(map.texdata[info.texdata as usize])
        .detail_type
        .as_deref()
}

pub(super) fn requested(map: &Map, models: &[emit::Model]) -> bool {
    models
        .iter()
        .flat_map(|model| &model.faces)
        .any(|face| detail_type(map, face).is_some())
}

struct Random {
    state: u32,
    scale_state: u32,
}

impl Random {
    fn face(face: &Face) -> Result<Self, String> {
        let side = *face
            .source_sides
            .first()
            .ok_or("Material detail scattering requires an authored face ID")?;
        Ok(Self::for_side(side, &face.winding.0))
    }

    fn for_side(mut seed: u32, points: &[DVec3]) -> Self {
        for point in points {
            for value in crate::emit::stored_vertex(*point).as_vec3().to_array() {
                seed = seed.rotate_left(5) ^ value.to_bits();
            }
        }
        Self {
            state: seed,
            scale_state: seed.rotate_left(16) ^ SPRITE_SCALE_SEED,
        }
    }

    fn unit(&mut self) -> f64 {
        Self::next(&mut self.state)
    }

    fn next(state: &mut u32) -> f64 {
        *state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
        (f64::from((*state >> 16) & 0x7fff) + 0.5) / 32_768.0
    }

    fn sprite_scale(&mut self, deviation: f64) -> Result<f32, String> {
        if deviation == 0.0 {
            return Ok(1.0);
        }
        let radial = (-2.0 * Self::next(&mut self.scale_state).ln()).sqrt();
        let angle = std::f64::consts::TAU * Self::next(&mut self.scale_state);
        let scale = (1.0 + deviation * radial * angle.cos()).abs() as f32;
        if !scale.is_finite() || scale <= 0.0 || scale > 6.0 {
            return Err("Detail sprite Gaussian scale does not fit positive native bounds".into());
        }
        Ok(scale)
    }
}

fn angles(normal: DVec3, upright: bool, yaw: f64) -> [f32; 3] {
    if upright {
        return [0.0, yaw as f32, 0.0];
    }
    let arbitrary = if normal.x.abs() > 0.999 {
        DVec3::Y
    } else {
        DVec3::X
    };
    let y = normal.cross(arbitrary).normalize();
    let x = y.cross(normal).normalize();
    let rotation = DQuat::from_mat3(&DMat3::from_cols(x, y, normal))
        * DQuat::from_rotation_z(yaw.to_radians());
    let (yaw, pitch, roll) = rotation.to_euler(EulerRot::ZYX);
    [pitch, yaw, roll].map(|value| value.to_degrees() as f32)
}

fn place(
    model: &Model,
    point: DVec3,
    normal: DVec3,
    center: DVec3,
    builder: &mut Builder,
    random: &mut Random,
    control: &Control,
) -> Result<(), String> {
    if normal.z < model.max_cos {
        return Ok(());
    }
    if normal.z < model.min_cos
        && random.unit() > (normal.z - model.max_cos) / (model.min_cos - model.max_cos)
    {
        return Ok(());
    }
    let origin = point.as_vec3();
    let mut prop = DetailProp {
        origin: origin.to_array(),
        angles: angles(normal, model.upright, random.unit() * 360.0),
        ..Default::default()
    };
    let inward = center - origin.as_dvec3();
    let leaf_point = origin.as_dvec3()
        + normal * LEAF_BIAS
        + inward * (LEAF_BIAS / inward.length().max(LEAF_BIAS));
    match &model.asset {
        Asset::Model { path, orientation } => {
            prop.orientation = *orientation;
            builder.add(path, prop, leaf_point, None, model.lighting_tint, control)
        }
        Asset::Sprite(sprite) => {
            prop.scale = random.sprite_scale(sprite.random_scale)?;
            prop.orientation = sprite.orientation;
            prop.sway = sprite.sway;
            prop.kind = sprites::KIND;
            if let Some(shape) = sprite.shape {
                prop.kind = shape.kind;
                prop.shape_angle = shape.angle;
                prop.shape_size = shape.size;
            }
            builder.add_sprite(
                sprite.record,
                prop,
                leaf_point,
                model.lighting_tint,
                control,
            )
        }
    }
}

fn emit_face(
    map: &Map,
    face: &Face,
    definition: &Definition,
    terrain_scatter: &mut terrain::Scatter<'_>,
    builder: &mut Builder,
    budget: &mut Budget,
    control: &Control,
) -> Result<(), String> {
    if let Some(index) = face.displacement {
        return terrain::emit(
            terrain_scatter,
            face,
            index,
            definition,
            builder,
            budget,
            control,
        );
    }
    let material = map
        .materials
        .get(map.texdata[map.texinfos.infos[face.texinfo].texdata as usize]);
    if material.contents & (contents::WATER | contents::SLIME | contents::AREAPORTAL) != 0 {
        return Err(
            "Material detail scattering requires a solid world or func_detail surface".into(),
        );
    }
    let models = definition.flat_models()?;
    if models.is_empty() {
        return Ok(());
    }
    let mut random = Random::face(face)?;
    let normal = map.planes.get(face.plane).normal;
    let points = face
        .winding
        .0
        .iter()
        .copied()
        .map(crate::emit::stored_vertex)
        .collect::<Vec<_>>();
    let first = *points
        .first()
        .ok_or("Detail scattering face has no polygon")?;
    for triangle in points[1..].windows(2) {
        control.checkpoint()?;
        let e1 = triangle[0] - first;
        let e2 = triangle[1] - first;
        let area = e1.cross(e2).length() * 0.5;
        let count = definition.samples(area, budget)?;
        for _ in 0..count {
            control.checkpoint()?;
            let mut u = random.unit();
            let mut v = random.unit();
            if u + v > 1.0 {
                u = 1.0 - u;
                v = 1.0 - v;
            }
            let choice = random.unit();
            let Some(model) = selected_model(models, choice) else {
                continue;
            };
            place(
                model,
                first + u * e1 + v * e2,
                normal,
                face.winding.center(),
                builder,
                &mut random,
                control,
            )?;
        }
    }
    Ok(())
}

pub fn generated_detail_dictionary_path(vmf: &Vmf) -> Result<String, String> {
    let raw = vmf
        .world
        .properties
        .get("detailvbsp")
        .unwrap_or("detail.vbsp")
        .trim();
    let raw = if raw.is_empty() { "detail.vbsp" } else { raw };
    let path = asset_relative(raw).map_err(|error| error.to_string())?;
    if !path.ends_with(".vbsp") {
        return Err("World detailvbsp must name a game-relative .vbsp dictionary".into());
    }
    Ok(path)
}

pub fn parse_generated_detail_dictionary(bytes: &[u8]) -> Result<Vec<Node>, String> {
    if bytes.len() > MAX_GENERATED_DETAIL_DICTIONARY_BYTES {
        return Err("Detail dictionary exceeds 2 MiB".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let nodes =
        keyvalues::parse_bounded(text.trim_start_matches('\u{feff}'), 8, MAX_DICTIONARY_NODES)
            .map_err(|error| error.to_string())?;
    let [root]: [Node; 1] = nodes
        .try_into()
        .map_err(|_| "Detail dictionary requires one root block")?;
    match root.value {
        keyvalues::Value::Block(nodes) => Ok(nodes),
        _ => Err("Detail dictionary requires one root block".into()),
    }
}

fn dictionary(vmf: &Vmf, builder: &Builder) -> Result<Vec<Node>, String> {
    let path = generated_detail_dictionary_path(vmf)?;
    let bytes = builder
        .sources
        .read_asset(builder.fs, &path, MAX_GENERATED_DETAIL_DICTIONARY_BYTES)
        .map_err(|error| format!("Detail dictionary {path}: {error}"))?
        .ok_or_else(|| format!("Detail dictionary {path} was not found"))?;
    parse_generated_detail_dictionary(bytes.bytes())
        .map_err(|error| format!("Detail dictionary {path}: {error}"))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bake(
    vmf: &Vmf,
    map: &Map,
    models: &[emit::Model],
    terrain_side_aliases: &[TerrainSideAliases],
    builder: &mut Builder,
    lighting_tint: Tint,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    if !requested(map, models) {
        return Ok(());
    }
    control.checkpoint()?;
    let dictionary = dictionary(vmf, builder).and_then(|nodes| {
        let lighting_tint = lighting_tint.with_dictionary_override(value(&nodes, tint::KEY)?)?;
        Ok((nodes, lighting_tint))
    });
    let (nodes, lighting_tint) = match dictionary {
        Ok(dictionary) => dictionary,
        Err(message) => {
            report.diagnostics.push(Diagnostic::error(
                message,
                Some(format!("entity:{}", vmf.world.id)),
                None,
            ));
            return Ok(());
        }
    };
    let mut definitions = BTreeMap::new();
    let mut budget = Budget::default();
    let mut terrain_scatter = terrain::Scatter::new(&map.terrains, terrain_side_aliases, control)?;
    let mut empty_reported = BTreeSet::new();
    for model in models {
        for face in &model.faces {
            control.checkpoint()?;
            let Some(name) = detail_type(map, face) else {
                continue;
            };
            let result = (|| {
                if model.entity != 0 {
                    return Err("Material detail scattering on runtime brush models is unsupported; use world or func_detail surfaces".into());
                }
                if !definitions.contains_key(name) {
                    let matches = nodes
                        .iter()
                        .filter(|node| node.key.eq_ignore_ascii_case(name))
                        .collect::<Vec<_>>();
                    if matches.len() != 1 {
                        return Err(format!(
                            "Material %detailtype {name} must name exactly one dictionary type"
                        ));
                    }
                    let fields = matches[0]
                        .children()
                        .ok_or("Detail type requires a block")?;
                    let parsed = definition(fields, lighting_tint)?;
                    definitions.insert(name.to_owned(), parsed);
                }
                let definition = &definitions[name];
                if face.displacement.is_none()
                    && definition
                        .flat_models()
                        .is_ok_and(|models| models.is_empty())
                    && empty_reported.insert(name.to_owned())
                {
                    report.diagnostics.push(Diagnostic::info(
                        format!("Material %detailtype {name} selects an empty group for flat-face alpha 1; this type emits no detail models on flat faces"),
                        None, None));
                }
                emit_face(
                    map,
                    face,
                    definition,
                    &mut terrain_scatter,
                    builder,
                    &mut budget,
                    control,
                )
            })();
            if let Err(message) = result {
                control.checkpoint()?;
                let source = face.source_sides.first().and_then(|side| {
                    map.brushes
                        .iter()
                        .find(|brush| {
                            brush
                                .sides
                                .iter()
                                .any(|candidate| candidate.source_id == Some(*side))
                        })
                        .map(|brush| format!("solid:{}", brush.id))
                });
                report.diagnostics.push(Diagnostic::error(
                    format!("Material %detailtype {name}: {message}"),
                    source,
                    Some(face.winding.center()),
                ));
                return Ok(());
            }
        }
    }
    Ok(())
}
