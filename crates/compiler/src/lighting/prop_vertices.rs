use std::collections::BTreeMap;
use std::io;

use glam::{DAffine3, DVec3, EulerRot, Mat3, Vec3};
use source_formats::{
    bsp::{Bsp, LightingKind, StaticProp},
    gamefs::GameFs,
    model::{HardwareLayout, HardwareLimits, Model, Vertex},
    vhv,
    vmf::{Entity, Vmf},
};

use super::bake::{Allocation, Budget, Emitter};
use super::culling::Candidates;
use super::receivers;
use crate::map::{MAX_COMPILE_COORD, Map};
use crate::prop_lighting_assets::{
    Channel, GeneratedAsset, PropLightingPlan, Receiver, SourceAsset,
};
use crate::{Control, Diagnostic, PropVertexLightingStats, Report};
use crate::{tree::Tree, visibility::Visibility};

mod assets;
pub use assets::load_prop_vertex_material;
mod color;
mod indirect;
mod sources;
mod texels;
pub(super) use sources::{SourceSnapshot, SourceTriangle};
mod channel;
pub(super) use channel::{advance_channel, begin_channel, publish_channel};

const MAX_RECEIVERS: usize = 1024;
const MAX_MODELS: usize = 128;
const MAX_VERTICES: usize = 4_000_000;
const MAX_GENERATED_BYTES: usize = 64 * 1024 * 1024;
const DISABLED: u32 = 0x40;
const IGNORE_NORMALS: u32 = 0x08;
const NO_SELF_SHADOW: u32 = 0x80;

struct ModelData {
    model: Model,
    layout: HardwareLayout,
}

struct BoundReceiver {
    metadata: Receiver,
    prop: StaticProp,
    source: usize,
    model: usize,
}

pub(super) struct Prepared {
    models: Vec<ModelData>,
    receivers: Vec<BoundReceiver>,
    output: LightingOutput,
    sources: Vec<SourceAsset>,
    missing: Vec<String>,
    stats: PropVertexLightingStats,
    allocation: Allocation,
    source_allocation: Allocation,

    reflection: Option<sources::Plan>,
}

impl Prepared {
    pub(super) fn has_texels(&self) -> bool {
        self.stats.texel_props != 0
    }

    pub(super) fn plan_samples(&self, bounces: u8, budget: &mut Budget<'_>) -> Result<(), String> {
        let overflow = "Prop lighting planned sample count overflow";
        let mut samples = match &self.reflection {
            Some(plan) => plan
                .vertices
                .checked_mul(1 + usize::from(bounces))
                .ok_or(overflow)?,
            None => 0,
        };
        for receiver in &self.receivers {
            if self.reflection.is_none() {
                samples = samples
                    .checked_add(self.models[receiver.model].layout.vertices.len())
                    .ok_or(overflow)?;
            }
            if let Some([w, h]) = receiver.metadata.texel_size {
                samples = samples.checked_add((w * h) as usize).ok_or(overflow)?;
            }
        }
        budget.plan_samples(samples)?;
        budget.samples_planned_complete();
        Ok(())
    }

    pub(super) fn check_lightmap_ranges(
        &self,
        map: &Map,
        lights: &[Emitter],
        budget: &mut Budget<'_>,
    ) -> Result<(), String> {
        budget.consume(map.entities.len())?;
        let dynamics = map
            .entities
            .iter()
            .filter(|e| e.classname.eq_ignore_ascii_case("light_dynamic"));
        let count = dynamics.clone().count();
        let _allocation = budget.reserve::<(u32, Vec3, f32)>(count)?;
        let mut dynamic_ranges = Vec::with_capacity(count);
        let Some(prop) = self
            .receivers
            .iter()
            .find(|r| r.metadata.texel_size.is_some())
        else {
            return Ok(());
        };
        for entity in dynamics {
            budget.consume(entity.properties.len() * 4 + 1)?;
            let Some((origin, radius)) =
                source_formats::bsp::dynamic_model_range(&entity.properties).map_err(|e| {
                    format!(
                        "Cannot check prop entity:{} lightmap against light_dynamic entity:{}: {e}",
                        prop.source, entity.id
                    )
                })?
            else {
                continue;
            };
            dynamic_ranges.push((entity.id, Vec3::from_array(origin), radius));
        }
        if dynamic_ranges.is_empty()
            && !lights
                .iter()
                .any(|l| matches!(l, Emitter::Point(p) if p.style != 0))
        {
            return Ok(());
        }
        for receiver in &self.receivers {
            if receiver.metadata.texel_size.is_none() {
                continue;
            }
            let model = &self.models[receiver.model].model;
            budget.consume(model.body_groups.len() + 32)?;
            let [min, max] = model
                .bounds_for_body(0)
                .ok_or("Missing prop lightmap receiver bounds")?
                .map(|p| DVec3::from_array(p.map(f64::from)));
            let inverse = receiver
                .prop
                .transform()
                .map_err(|e| e.to_string())?
                .inverse();
            let [lo, hi] = model.header.render_bounds().map(Vec3::from_array);
            let [pitch, yaw, roll] = receiver.prop.angles.map(f32::to_radians);
            let rotation = Mat3::from_euler(EulerRot::ZYX, yaw, pitch, roll);
            let middle = rotation * ((lo + hi) * 0.5) + Vec3::from_array(receiver.prop.origin);
            let half = rotation.abs() * ((hi - lo) * 0.5);
            let hits_mesh = |origin: DVec3, radius: f64| {
                let local = inverse.transform_point3(origin);
                radius <= 0.0 || local.distance_squared(local.clamp(min, max)) <= radius * radius
            };
            let reaches = |origin: Vec3, radius: f32| {
                let nearest = origin.clamp(middle - half, middle + half);
                hits_mesh(origin.as_dvec3(), f64::from(radius))
                    || origin.distance_squared(nearest) <= radius * radius
            };
            for &(source, origin, radius) in &dynamic_ranges {
                let received = origin.map(map_core::fog::received_coordinate);
                budget.consume(96)?;
                if reaches(origin, radius) || (origin != received && reaches(received, radius)) {
                    return Err(format!(
                        "Prop entity:{} needs static lighting for its lightmap. light_dynamic entity:{source} can reach the model bounds. Limit its distance, enable No Models or turn off Bake lightmap on the prop.",
                        receiver.source
                    ));
                }
            }
            for light in lights {
                budget.consume(1)?;
                let Emitter::Point(light) = light else {
                    continue;
                };
                if light.style == 0 {
                    continue;
                }
                budget.consume(64)?;
                let native = light.world_light();
                if hits_mesh(light.origin, light.falloff.radius)
                    || reaches(Vec3::from_array(native.origin), native.radius)
                {
                    return Err(format!(
                        "Prop entity:{} needs static lighting for its lightmap. Style {} from light entity:{} can reach the model bounds. Limit its maximum distance or turn off Bake lightmap on the prop.",
                        receiver.source, light.style, light.source_id
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(super) struct Context<'a> {
    pub map: &'a Map<'a>,
    pub tree: &'a Tree,
    pub visibility: &'a Visibility,
    pub direct: receivers::Context<'a>,
}

pub(super) struct Indirect<'a> {
    pub surfaces: &'a super::radiance::SurfaceIndex,
    pub quality: crate::SkyQuality,
}

pub(super) struct Settings<'a> {
    pub vmf: &'a Vmf,
    pub prop_sources: &'a [usize],
    pub fs: &'a GameFs,
    pub reflect_static_props: bool,
    pub packed: bool,
    pub prop_shadows: &'a super::shadows::ShadowIndex<super::props::PropTriangle>,
}

fn source(vmf: &Vmf, id: usize) -> Result<&Entity, String> {
    let mut matches = vmf
        .entities
        .iter()
        .filter(|entity| entity.id as usize == id);
    let entity = matches
        .next()
        .ok_or("Emitted prop source entity is missing")?;
    if matches.next().is_some()
        || entity.hidden
        || !entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("prop_static"))
    {
        return Err(
            "Emitted prop source identity is ambiguous or no longer a visible prop_static".into(),
        );
    }
    Ok(entity)
}

fn admit_model(data: &ModelData) -> Result<(), String> {
    if data.model.body_groups.len() != 1
        || data.model.body_groups[0].variants.len() != 1
        || data.layout.root_lod != 0
    {
        return Err("Baked prop vertices currently require one bodypart, one model variant and authored root LOD 0".into());
    }
    if data.layout.sections.is_empty()
        || data
            .layout
            .sections
            .iter()
            .any(|section| section.vertices.is_empty())
    {
        return Err("Baked prop vertices require nonempty hardware strip groups".into());
    }
    Ok(())
}

fn admit_prop(entity: &Entity, prop: &StaticProp, model: &str) -> Result<(), String> {
    if prop.dx_levels != [0; 2] {
        return Err("Baked prop vertices currently require unrestricted prop DX levels and the DX90 companion".into());
    }
    let path = crate::static_props::model_path(entity)?;
    if path != model {
        return Err("Emitted static-prop ordinal does not match its source model".into());
    }
    if entity
        .properties
        .unique("body")?
        .is_some_and(|value| value.trim().parse::<f64>().ok() != Some(0.0))
    {
        return Err("Baked prop vertices require body 0".into());
    }
    if !source_formats::model_scale::is_unit_f64(entity)? {
        return Err("Baked prop vertices require modelscale 1".into());
    }
    Ok(())
}

pub(super) fn prepare<'a>(
    settings: Settings<'a>,
    mut tracker: super::asset_tracking::Tracker<'a>,
    bsp: &Bsp,
    report: &mut Report,
    budget: &mut Budget<'_>,
) -> Result<Option<Prepared>, String> {
    let Settings {
        vmf,
        prop_sources,
        fs,
        reflect_static_props,
        packed,
        prop_shadows,
    } = settings;
    let start = budget.work();
    let Some(lump) = bsp.game_lumps.iter().find(|lump| lump.id == *b"sprp") else {
        if !prop_sources.is_empty() {
            return Err("Static-prop source ordinals exist without emitted records".into());
        }
        return Ok(None);
    };
    let _records =
        budget.reserve_bytes(lump.data.len() * 4 + std::mem::size_of_val(prop_sources))?;
    budget.consume(lump.data.len().div_ceil(64) + prop_sources.len())?;
    let props = bsp
        .static_props()
        .map_err(|error| error.to_string())?
        .ok_or("Static-prop records are missing")?;
    if props.props.len() != prop_sources.len() {
        return Err("Static-prop emitted-source ordinals do not match native records".into());
    }
    let count = props
        .props
        .iter()
        .filter(|prop| prop.flags & DISABLED == 0)
        .count();
    if count == 0 {
        return Ok(None);
    }
    if count > MAX_RECEIVERS {
        return Err("Baked prop vertices exceed their 1,024 receiver limit; explicitly disable vertex lighting on other props".into());
    }
    let mut assets = assets::Assets::new(&mut tracker, fs);
    let mut allocation = budget.reserve_bytes(
        count * size_of::<BoundReceiver>()
            + MAX_MODELS * size_of::<ModelData>()
            + count * 3 * size_of::<GeneratedAsset>(),
    )?;
    let mut models = Vec::with_capacity(MAX_MODELS);
    let mut receivers = Vec::with_capacity(count);
    let mut by_model = BTreeMap::new();
    let mut admitted_materials = BTreeMap::new();
    let mut source_materials = BTreeMap::new();
    let mut total_vertices = 0usize;
    let mut total_meshes = 0usize;
    for (ordinal, (prop, &source_id)) in props.props.iter().zip(prop_sources).enumerate() {
        budget.consume(1)?;
        if prop.flags & DISABLED != 0 {
            continue;
        }
        budget.consume(vmf.entities.len())?;
        let entity = match source(vmf, source_id) {
            Ok(entity) => entity,
            Err(error) => {
                report.diagnostics.push(Diagnostic::error(
                    error,
                    Some(format!("entity:{source_id}")),
                    Some(DVec3::from_array(prop.origin.map(f64::from))),
                ));
                return Err("Static-prop emitted-source identity failed".into());
            }
        };
        let result = (|| {
            let path = props
                .model_name(usize::from(prop.model))
                .map_err(|error| error.to_string())?;
            admit_prop(entity, prop, path)?;
            let texel_size = crate::static_props::lightmap_size(entity)?;
            let texels = texel_size.is_some();
            let model_index = match by_model.get(path).copied() {
                Some(index) => index,
                None => {
                    if models.len() >= MAX_MODELS {
                        return Err(
                            "Baked prop vertices exceed their 128 unique-model limit".into()
                        );
                    }
                    let stem = path
                        .strip_suffix(".mdl")
                        .ok_or("Static-prop model must end in .mdl")?;
                    let mdl = assets.required(path, budget)?;
                    if mdl.get(377).copied() != Some(0) {
                        return Err(
                            "Baked prop vertices currently require authored MDL root LOD 0".into(),
                        );
                    }
                    let vvd = assets.required(&format!("{stem}.vvd"), budget)?;
                    let vtx = assets.required(&format!("{stem}.dx90.vtx"), budget)?;
                    let (model, layout) = Model::parse_with_hardware(
                        &mdl,
                        &vvd,
                        &vtx,
                        HardwareLimits {
                            sections: crate::prop_lighting_assets::MAX_RECEIVER_MESHES,
                            vertices: MAX_VERTICES - total_vertices,
                            ..HardwareLimits::default()
                        },
                        &mut |charge| {
                            budget.consume(charge.work).map_err(io::Error::other)?;
                            allocation
                                .grow(budget, charge.bytes)
                                .map_err(io::Error::other)
                        },
                    )
                    .map_err(|error| format!("{path}: {error}"))?;
                    let data = ModelData { model, layout };
                    admit_model(&data)?;
                    allocation.grow(budget, path.len() * 2 + 256)?;
                    let index = models.len();
                    models.push(data);
                    by_model.insert(path.to_owned(), index);
                    index
                }
            };
            let data: &ModelData = &models[model_index];
            let skin = data
                .model
                .skins
                .get(prop.skin as usize)
                .ok_or("Baked prop skin is unavailable")?;
            for section in &data.layout.sections {
                budget.consume(1)?;
                let part = data
                    .model
                    .parts
                    .get(section.part)
                    .ok_or("Baked prop section has no MDL mesh")?;
                let material = *skin
                    .get(part.material)
                    .ok_or("Baked prop skin binding is unavailable")?;
                let reflected_material = if reflect_static_props {
                    budget.consume(
                        data.model.parts.len()
                            + source_materials.len().checked_ilog2().unwrap_or(0) as usize
                            + 1,
                    )?;
                    data.model.parts.iter().any(|part| {
                        !part.indices.is_empty() && skin.get(part.material) == Some(&material)
                    })
                } else {
                    false
                };
                let key = (model_index, material);
                let admitted = admitted_materials.get(&key).copied();
                let need_source = reflected_material && !source_materials.contains_key(&key);
                if need_source || admitted.is_none() || (texels && admitted == Some(false)) {
                    if admitted.is_none() {
                        allocation.grow(budget, 128)?;
                    }
                    if need_source {
                        allocation.grow(budget, 128 + 16 * size_of::<Allocation>())?;
                        source_materials.insert(
                            key,
                            assets.source_material(&data.model, material, texels, budget)?,
                        );
                    } else {
                        assets.material(&data.model, material, texels, budget)?;
                    }
                    admitted_materials.insert(key, texels || admitted == Some(true));
                }
            }
            total_vertices = total_vertices
                .checked_add(data.layout.vertices.len())
                .filter(|count| *count <= MAX_VERTICES)
                .ok_or(
                    "Baked prop vertices exceed their four-million total hardware-vertex limit",
                )?;
            total_meshes = total_meshes
                .checked_add(data.layout.sections.len())
                .ok_or("Baked prop section count overflow")?;
            allocation.grow(
                budget,
                path.len()
                    + data.layout.sections.len()
                        * size_of::<crate::prop_lighting_assets::MeshLayout>(),
            )?;
            let meshes = data
                .layout
                .sections
                .iter()
                .map(|section| {
                    vhv::MeshLayout {
                        lod: section.lod as u32,
                        vertex_count: section.vertices.len() as u32,
                    }
                    .into()
                })
                .collect();
            let metadata = Receiver {
                ordinal: ordinal as u32,
                paired_ordinal: None,
                model: path.to_owned(),
                checksum: data.layout.checksum as u32,
                meshes,
                texel_size,
            };
            if texels {
                crate::prop_lighting_assets::texel_layout(&metadata)
                    .map_err(|error| format!("{path}: {error}"))?;
            }
            receivers.push(BoundReceiver {
                metadata,
                prop: prop.clone(),
                source: source_id,
                model: model_index,
            });
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            budget.consume(0)?;
            report.diagnostics.push(Diagnostic::error(
                error,
                Some(format!("entity:{}", entity.id)),
                entity.origin(),
            ));
            return Err("Static-prop vertex receiver preparation failed".into());
        }
    }
    let asset_allocations = assets.finish();
    let reflection = if reflect_static_props {
        Some(sources::prepare(
            &models,
            &receivers,
            source_materials,
            prop_shadows,
            asset_allocations,
            report,
            budget,
        )?)
    } else {
        if !asset_allocations.is_empty() {
            return Err(
                "Static-prop receiver-only preparation retained unexpected source assets".into(),
            );
        }
        None
    };
    let reflected_source_props = reflection.as_ref().map_or(0, |plan| plan.source_props);
    let reflected_source_triangles = reflection.as_ref().map_or(0, sources::Plan::triangle_count);
    let reflected_source_vertices = reflection.as_ref().map_or(0, |plan| plan.source_vertices);
    let (sources, missing, source_allocation) = tracker.finish();
    let texel_props = receivers
        .iter()
        .filter(|r| r.metadata.texel_size.is_some())
        .count();
    Ok(Some(Prepared {
        models,
        receivers,
        output: LightingOutput {
            separate: packed.then(Vec::new),
            assets: Vec::with_capacity(count * 3),
            allocation: budget.reserve_bytes(0)?,
            bytes: 0,
        },
        sources,
        missing,
        stats: PropVertexLightingStats {
            props: count,
            texel_props,
            models: by_model.len(),
            meshes: total_meshes,
            vertices: total_vertices,
            work: budget.work() - start,
            reflected_source_props,
            reflected_source_triangles,
            reflected_source_vertices,
            ..Default::default()
        },
        allocation,
        source_allocation,

        reflection,
    }))
}

fn vertex_sample(vertex: &Vertex, placement: &DAffine3) -> Result<receivers::Sample, String> {
    sample(
        DVec3::from_array(vertex.position.map(f64::from)),
        DVec3::from_array(vertex.normal.map(f64::from)),
        placement,
    )
}

fn sample(
    position: DVec3,
    normal: DVec3,
    placement: &DAffine3,
) -> Result<receivers::Sample, String> {
    let point = placement.transform_point3(position);
    let normal = placement
        .transform_vector3(normal)
        .try_normalize()
        .ok_or("Baked prop vertex normal is invalid")?;
    if !point.is_finite() || point.abs().max_element() > MAX_COMPILE_COORD {
        return Err("Baked prop vertex exceeds finite Source compile coordinates".into());
    }
    Ok(receivers::Sample {
        point,
        normal,
        origin: point,
    })
}

fn validate_point(
    ctx: &receivers::Context<'_>,
    ordinal: u32,
    point: DVec3,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    let buried = ctx.shadows.nearest(
        point,
        point,
        &mut |work| budget.consume(work),
        &mut |hull| {
            if !hull.occupies_world() {
                return Ok(None);
            }
            for plane in &hull.planes {
                let distance = plane.distance_to(point) / plane.normal.length();
                if !distance.is_finite() {
                    return Err("Prop receiver hull distance must be finite".into());
                }
                if distance >= -super::shadows::CONTACT_EPSILON {
                    return Ok(None);
                }
            }
            Ok(Some((0.0, ())))
        },
    )?;
    if buried.is_some() {
        return Err("Baked prop sample is buried inside a world brush beyond the 1e-6 boundary band; embedded-vertex recovery is unsupported".into());
    }
    let terrain = ctx.terrain.nearest(
        point,
        point,
        &mut |work| budget.consume(work),
        &mut |triangle| Ok(triangle.point_contact(point)?.then_some((0.0, ()))),
    )?;
    if terrain.is_some() {
        return Err("Baked prop sample touches a terrain triangle within 1e-6 units; triangle support contacts are unsupported".into());
    }
    let props = ctx.props.nearest(
        point,
        point,
        &mut |work| budget.consume(work),
        &mut |triangle| Ok(triangle.point_contact(point, ordinal)?.then_some((0.0, ()))),
    )?;
    if props.is_some() {
        return Err("Baked prop sample touches another prop triangle within 1e-6 units; triangle support contacts are unsupported".into());
    }
    Ok(())
}

enum SampleSite {
    Vertex(usize),
    Triangle(usize),
}

#[allow(clippy::too_many_arguments)]
fn receiver_color(
    site: SampleSite,
    sample: receivers::Sample,
    receiver: &BoundReceiver,
    ctx: &Context<'_>,
    indirect: Option<&Indirect<'_>>,
    angular: super::ReceiverAngularMode,
    directions: &[DVec3],
    cone: f64,
    base: Option<DVec3>,
    candidates: &mut Candidates,
    budget: &mut Budget<'_>,
) -> Result<DVec3, String> {
    budget.consume(if base.is_some() {
        4
    } else {
        receivers::STYLE_COUNT + 4
    })?;
    let point = sample.point;
    let normal = sample.normal;
    let result = (|| {
        let skipped_owner =
            (receiver.prop.flags & NO_SELF_SHADOW != 0).then_some(receiver.metadata.ordinal);
        let mut color = if let Some(base) = base {
            base
        } else {
            validate_point(&ctx.direct, receiver.metadata.ordinal, point, budget)?;
            let cluster = candidates.cluster(point, ctx.map, ctx.tree, ctx.visibility, budget)?;
            let colors = receivers::direct_with_reception(
                &ctx.direct,
                candidates,
                cluster,
                sample,
                true,
                receivers::Reception {
                    angular,
                    skip_owner: skipped_owner,
                    receiving_triangle: match site {
                        SampleSite::Vertex(_) => None,
                        SampleSite::Triangle(triangle) => Some(super::props::PropPrimitive {
                            owner: receiver.metadata.ordinal,
                            triangle,
                        }),
                    },
                    styles: receivers::Styles::StaticOnly,
                },
                budget,
            )?;
            if colors.iter().skip(1).any(|color| *color != DVec3::ZERO) {
                return Err("Baked prop vertices cannot store nonzero light styles".into());
            }
            colors[0]
        };
        if let Some(indirect) = indirect {
            color += indirect::gather(
                angular,
                normal,
                directions,
                ctx.direct.ambient_directions,
                &mut |direction| {
                    let mut total = DVec3::ZERO;
                    indirect.surfaces.trace(
                        point,
                        direction,
                        cone,
                        &super::transport::Scene {
                            shadows: ctx.direct.shadows,
                            terrain: ctx.direct.terrain,
                            props: ctx.direct.props,
                            model: None,
                        },
                        skipped_owner,
                        budget,
                        &mut |hit, _| {
                            if !hit.sky && hit.front {
                                total += hit.color * 255.0;
                            }
                            Ok(())
                        },
                    )?;
                    Ok(total)
                },
            )?;
        }
        Ok::<_, String>(color)
    })();
    result.map_err(|error| {
        let site = match site {
            SampleSite::Vertex(index) => format!("vertex {index}"),
            SampleSite::Triangle(index) => format!("lightmap triangle {index}"),
        };
        format!(
            "{site} at ({:.6}, {:.6}, {:.6}): {error}",
            point.x, point.y, point.z,
        )
    })
}

struct LightingOutput {
    assets: Vec<GeneratedAsset>,
    separate: Option<Vec<GeneratedAsset>>,
    allocation: Allocation,
    bytes: usize,
}

impl LightingOutput {
    fn reserve(&mut self, bytes: usize, budget: &mut Budget<'_>) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= MAX_GENERATED_BYTES)
            .ok_or("Baked prop VHV and PPL output exceeds its aggregate 64 MiB limit")?;
        self.allocation.grow(budget, bytes)?;
        budget.consume(bytes.div_ceil(64))
    }

    fn vertices(
        &mut self,
        receiver: &Receiver,
        kind: LightingKind,
        meshes: Vec<vhv::Mesh>,
        budget: &mut Budget<'_>,
    ) -> Result<(), String> {
        let file = vhv::File {
            checksum: receiver.checksum,
            meshes,
        };
        let limits = vhv::Limits::default();
        self.reserve(
            file.encoded_len(limits)
                .map_err(|error| error.to_string())?,
            budget,
        )?;
        self.assets.push(GeneratedAsset {
            ordinal: receiver.ordinal,
            channel: kind.into(),
            data: file.to_bytes(limits).map_err(|error| error.to_string())?,
        });
        Ok(())
    }
}

pub(super) fn bake_channel(
    prepared: &mut Prepared,
    ctx: &Context<'_>,
    indirect: Option<Indirect<'_>>,
    kind: LightingKind,
    candidates: &mut Candidates,
    report: &mut Report,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    let start = budget.work();
    let _directions = budget.reserve::<DVec3>(
        indirect
            .as_ref()
            .map_or(0, |indirect| indirect.quality.directions()),
    )?;
    let directions = if let Some(indirect) = &indirect {
        budget.consume(indirect.quality.directions())?;
        super::bounce::directions(indirect.quality.directions())
    } else {
        Vec::new()
    };
    let normal_cone = indirect::cone(super::ReceiverAngularMode::Normal, directions.len());
    let sphere_cone = if indirect.is_some() {
        indirect::cone(
            super::ReceiverAngularMode::IgnoreNormals,
            ctx.direct.ambient_directions.len(),
        )
    } else {
        0.0
    };
    for receiver_index in 0..prepared.receivers.len() {
        let receiver = &prepared.receivers[receiver_index];
        budget.consume(1)?;
        let angular = if receiver.prop.flags & IGNORE_NORMALS != 0 {
            super::ReceiverAngularMode::IgnoreNormals
        } else {
            super::ReceiverAngularMode::Normal
        };
        let cone = match angular {
            super::ReceiverAngularMode::Normal => normal_cone,
            super::ReceiverAngularMode::IgnoreNormals => sphere_cone,
        };
        let data = &prepared.models[receiver.model];
        let placement = receiver
            .prop
            .transform()
            .map_err(|error| error.to_string())?;
        let result = (|| {
            if let Some(size) = receiver.metadata.texel_size {
                texels::bake(
                    &receiver.metadata,
                    &data.model,
                    size,
                    kind,
                    &mut prepared.output,
                    budget,
                    |triangle, point, normal, budget| {
                        receiver_color(
                            SampleSite::Triangle(triangle),
                            sample(point, normal, &placement)?,
                            receiver,
                            ctx,
                            indirect.as_ref(),
                            angular,
                            &directions,
                            cone,
                            None,
                            candidates,
                            budget,
                        )
                    },
                )?;
            }
            if prepared.reflection.is_some() {
                return Ok(());
            }
            let _cache = budget.reserve::<Option<vhv::Bgra8>>(data.model.vertices.len())?;
            let _meshes = budget.reserve::<vhv::Mesh>(data.layout.sections.len())?;
            let _colors = budget.reserve::<vhv::Bgra8>(data.layout.vertices.len())?;
            let mut cached = vec![None; data.model.vertices.len()];
            let mut meshes = Vec::with_capacity(data.layout.sections.len());
            for section in &data.layout.sections {
                let mut colors = Vec::with_capacity(section.vertices.len());
                for &index in &data.layout.vertices[section.vertices.clone()] {
                    budget.consume(1)?;
                    let index = index as usize;
                    let color = match cached[index] {
                        Some(color) => color,
                        None => {
                            let color = color::encode(receiver_color(
                                SampleSite::Vertex(index),
                                vertex_sample(&data.model.vertices[index], &placement)?,
                                receiver,
                                ctx,
                                indirect.as_ref(),
                                angular,
                                &directions,
                                cone,
                                None,
                                candidates,
                                budget,
                            )?)?;
                            cached[index] = Some(color);
                            color
                        }
                    };
                    colors.push(color);
                    budget.finish_sample();
                }
                meshes.push(vhv::Mesh {
                    layout: vhv::MeshLayout {
                        lod: section.lod as u32,
                        vertex_count: section.vertices.len() as u32,
                    },
                    colors,
                });
            }
            prepared
                .output
                .vertices(&receiver.metadata, kind, meshes, budget)
        })();
        if let Err(error) = result {
            let receiver = &prepared.receivers[receiver_index];
            budget.consume(0)?;
            report.diagnostics.push(Diagnostic::error(
                error,
                Some(format!("entity:{}", receiver.source)),
                Some(DVec3::from_array(receiver.prop.origin.map(f64::from))),
            ));
            return Err("Static-prop lighting failed".into());
        }
    }
    prepared.stats.work += budget.work() - start;
    Ok(())
}

pub(super) fn finish(
    prepared: Prepared,
    bsp: &mut Bsp,
    dual: bool,
    fs: &GameFs,
    packed: Option<&mut crate::static_prop_assets::StaticPropAssetPlan>,
    control: &Control,
    budget: &mut Budget<'_>,
) -> Result<(PropLightingPlan, PropVertexLightingStats), String> {
    let Prepared {
        models,
        receivers,
        mut output,
        sources,
        mut missing,
        mut stats,
        allocation,
        source_allocation,

        reflection,
    } = prepared;
    drop(reflection);
    drop(models);
    let start = budget.work();
    let mut receivers: Vec<_> = receivers.into_iter().map(|bound| bound.metadata).collect();
    if let Some(extra) = output.separate.take().filter(|extra| !extra.is_empty()) {
        let plan = packed.ok_or("Independent prop lightmaps require packed prop assets")?;
        texels::pair(
            &mut receivers,
            &mut output,
            extra,
            bsp,
            plan,
            budget,
            control,
        )?;
        missing.extend(plan.generated_paths().map(str::to_owned));
    }
    let LightingOutput {
        assets: generated,
        allocation: output_allocation,
        bytes: generated_bytes,
        ..
    } = output;
    for asset in &generated {
        let bytes = asset.data.len();
        match asset.channel {
            Channel::Ldr => stats.ldr_bytes += bytes,
            Channel::Hdr => stats.hdr_bytes += bytes,
            Channel::Texels => stats.texel_bytes += bytes,
        }
    }
    let source_bytes = sources.iter().map(|source| source.bytes).sum::<usize>();
    let _publication = budget.reserve_bytes(
        MAX_GENERATED_BYTES * 3 + generated_bytes * 3 + source_bytes * 2 + 2 * 1024 * 1024,
    )?;
    budget.consume(
        3 * MAX_GENERATED_BYTES.div_ceil(64)
            + source_bytes.div_ceil(64)
            + generated_bytes.div_ceil(64),
    )?;
    let channels = if dual {
        vec![Channel::Ldr, Channel::Hdr]
    } else {
        vec![Channel::Ldr]
    };
    let plan = PropLightingPlan::new(
        bsp, channels, receivers, generated, sources, missing, fs, control,
    )
    .map_err(|error| error.to_string())?;
    plan.attach(bsp, control)
        .map_err(|error| error.to_string())?;
    stats.asset_bytes = plan.entries().iter().map(|entry| entry.data.len()).sum();
    stats.work += budget.work() - start;
    drop(allocation);
    drop(source_allocation);
    drop(output_allocation);
    Ok((plan, stats))
}
