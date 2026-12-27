use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    sync::Arc,
};

use glam::{DQuat, DVec2, DVec3};
use source_formats::{
    bsp::{Bsp, StaticProp},
    gamefs::GameFs,
    model::Model,
    vmf::{Entity, Vmf},
    vmt::Material,
};

use super::asset_tracking::Tracker;
use super::bake::{Allocation, Budget};
use super::shadows::{ShadowIndex, ShadowObject, Triangle};
use super::transport::Coverage;
use crate::{Diagnostic, Report, map::MAX_COMPILE_COORD};

const MAX_TRIANGLES: usize = 262_144;
const MAX_ASSET_BYTES: usize = crate::MAX_BRUSH_SHADOW_ASSET_BYTES;
const MAX_MATERIAL_BYTES: usize = crate::MAX_BRUSH_SHADOW_MATERIAL_BYTES;
const MAX_MATERIAL_LOOKUPS: usize = crate::MAX_BRUSH_SHADOW_MATERIAL_LOOKUPS;
const MAX_TRACKING_BYTES: usize = 8 * MAX_MATERIAL_LOOKUPS * size_of::<Allocation>();
pub(super) const NO_SHADOW: u32 = 0x10;
const CAST_TEXTURE_SHADOWS: u32 = 0x0004_0000;

struct ExactMaterial {
    path: String,
    _allocation: Allocation,
}

struct ShadowMaterial {
    alpha: Option<Arc<alpha::Material>>,
    exact: Option<ExactMaterial>,
}

struct ExactPropSource {
    model: String,
    material: String,
    material_index: usize,
    entity: u32,
    owner: u32,
    skin: i32,
    _allocation: Allocation,
}

pub(super) mod alpha;

#[derive(Debug, Default)]
pub(crate) struct Stats {
    pub props: usize,
    pub models: usize,
    pub triangles: usize,
    pub disabled: usize,
    pub work: usize,
    pub alpha_triangles: usize,
    pub alpha_materials: usize,
    pub alpha_textures: usize,
    pub alpha_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PropPrimitive {
    pub owner: u32,
    pub triangle: usize,
}

pub(super) struct PropPose {
    origin: DVec3,
    rotation: DQuat,
}

impl PropPose {
    pub(super) fn new(prop: &StaticProp) -> Self {
        let angles = DVec3::from_array(prop.angles.map(f64::from));
        Self {
            origin: DVec3::from_array(prop.origin.map(f64::from)),
            rotation: map_core::query::source_angle_rotation(angles),
        }
    }

    pub(super) fn points(&self, points: [[f32; 3]; 3]) -> Result<[DVec3; 3], String> {
        let points = points
            .map(|point| self.origin + self.rotation * DVec3::from_array(point.map(f64::from)));
        if points
            .iter()
            .any(|point| !point.is_finite() || point.abs().max_element() > MAX_COMPILE_COORD)
        {
            return Err(format!(
                "Static-prop shadow vertices must fit ±{MAX_COMPILE_COORD} units"
            ));
        }
        Ok(points)
    }
}

#[derive(Clone)]
pub(super) struct PropTriangle {
    triangle: Triangle,
    primitive: PropPrimitive,
    alpha: Option<(Arc<alpha::Material>, [DVec2; 3])>,
    exact: Option<Arc<ExactPropSource>>,
}

impl PropTriangle {
    pub(super) fn new(points: [DVec3; 3], primitive: PropPrimitive) -> Result<Self, String> {
        Ok(Self {
            triangle: Triangle::new(points)?,
            primitive,
            alpha: None,
            exact: None,
        })
    }

    pub(super) fn primitive(&self) -> PropPrimitive {
        self.primitive
    }

    pub(super) fn exact_positions(&self) -> Result<[DVec3; 3], String> {
        let source = self
            .exact
            .as_ref()
            .ok_or("Exact emission prop triangle lacks original model/material admission")?;
        if source.owner != self.primitive.owner
            || source.model.is_empty()
            || source.material.is_empty()
        {
            return Err(format!(
                "Exact emission prop identity failed for entity:{} model {} skin {} material {} ({})",
                source.entity, source.model, source.skin, source.material, source.material_index
            ));
        }
        Ok(self.triangle.positions())
    }

    pub(super) fn exact_alpha(&self) -> Option<(&alpha::Material, [DVec2; 3])> {
        self.alpha
            .as_ref()
            .map(|(material, coordinates)| (material.as_ref(), *coordinates))
    }

    pub(super) fn set_alpha(
        &mut self,
        material: Option<Arc<alpha::Material>>,
        coordinates: [DVec2; 3],
    ) {
        self.alpha = material.map(|material| (material, coordinates));
    }

    pub(super) fn owned_by(&self, owner: Option<u32>) -> bool {
        owner == Some(self.primitive.owner)
    }

    pub(super) fn point_contact(&self, point: DVec3, receiver: u32) -> Result<bool, String> {
        if self.primitive.owner == receiver {
            return Ok(false);
        }
        self.triangle.point_contact(point)
    }

    pub(super) fn intersection(
        &self,
        start: DVec3,
        end: DVec3,
    ) -> Result<Option<(f64, [f64; 3])>, String> {
        self.triangle.intersection(start, end)
    }

    pub(super) fn point(&self, weights: [f64; 3]) -> DVec3 {
        self.triangle.point(weights)
    }

    pub(super) fn normal(&self) -> DVec3 {
        let a = self.point([1.0, 0.0, 0.0]);
        let b = self.point([0.0, 1.0, 0.0]);
        let c = self.point([0.0, 0.0, 1.0]);
        (a - b).cross(c - b).normalize()
    }

    pub(super) fn geometric_fraction(
        &self,
        start: DVec3,
        end: DVec3,
    ) -> Result<Option<f64>, String> {
        Ok(self
            .triangle
            .topological_intersection(start, end, 0.0)?
            .map(|(fraction, _)| fraction))
    }

    fn fraction(&self, start: DVec3, end: DVec3) -> Result<Option<f64>, String> {
        Ok(self
            .sampled_coverage(start, end)?
            .and_then(|(fraction, coverage)| (!coverage.clear()).then_some(fraction)))
    }

    pub(super) fn sampled_coverage(
        &self,
        start: DVec3,
        end: DVec3,
    ) -> Result<Option<(f64, Coverage)>, String> {
        let Some((fraction, weights)) = self.intersection(start, end)? else {
            return Ok(None);
        };
        Ok(Some((fraction, self.coverage(weights)?)))
    }

    pub(super) fn coverage(&self, weights: [f64; 3]) -> Result<Coverage, String> {
        let Some((material, coordinates)) = &self.alpha else {
            return Ok(Coverage::OPAQUE);
        };
        let uv = coordinates
            .iter()
            .zip(weights)
            .map(|(point, weight)| *point * weight)
            .sum();
        material.coverage(uv)
    }
}

impl ShadowObject for PropTriangle {
    const MAX_OBJECTS: usize = MAX_TRIANGLES;

    fn bounds(&self) -> (DVec3, DVec3) {
        self.triangle.bounds()
    }

    fn work(&self) -> usize {
        self.triangle.work() + if self.alpha.is_some() { 30 } else { 0 }
    }

    fn intersects(&self, start: DVec3, end: DVec3) -> Result<bool, String> {
        Ok(self.fraction(start, end)?.is_some())
    }

    fn fractional(&self) -> bool {
        self.alpha
            .as_ref()
            .is_some_and(|(material, _)| material.fractional())
    }
}

impl ShadowIndex<PropTriangle> {
    pub(super) fn accumulate_coverage(
        &self,
        start: DVec3,
        end: DVec3,
        skip_owner: Option<u32>,
        coverage: &mut Coverage,
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        if coverage.opaque() {
            return Ok(());
        }
        if !self.has_fractional() {
            if self.blocked_skipping_owner(start, end, skip_owner, consume)? {
                coverage.add(Coverage::OPAQUE);
            }
            return Ok(());
        }
        self.visit(start, end, consume, &mut |triangle| {
            if !triangle.owned_by(skip_owner)
                && let Some((_, value)) = triangle.sampled_coverage(start, end)?
            {
                coverage.add(value);
            }
            Ok(if coverage.opaque() {
                super::shadows::Visit::Stop
            } else {
                super::shadows::Visit::Continue(1.0)
            })
        })?;
        Ok(())
    }

    pub(super) fn accumulate_sky_coverage(
        &self,
        start: DVec3,
        end: DVec3,
        fraction: f64,
        skip_owner: Option<u32>,
        coverage: &mut Coverage,
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        if coverage.opaque() {
            return Ok(());
        }
        self.visit(start, end, consume, &mut |triangle| {
            if !triangle.owned_by(skip_owner)
                && let Some((hit, value)) = triangle.sampled_coverage(start, end)?
                && hit <= fraction + super::shadows::TRIANGLE_EPSILON
            {
                coverage.add(value);
            }
            Ok(if coverage.opaque() {
                super::shadows::Visit::Stop
            } else {
                super::shadows::Visit::Continue(fraction)
            })
        })?;
        Ok(())
    }

    pub(super) fn blocked_skipping_owner(
        &self,
        start: DVec3,
        end: DVec3,
        skip_owner: Option<u32>,
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<bool, String> {
        let Some(owner) = skip_owner else {
            return self.blocked(start, end, consume);
        };
        Ok(self
            .nearest(start, end, consume, &mut |triangle| {
                if triangle.owned_by(Some(owner)) {
                    return Ok(None);
                }
                Ok(triangle
                    .fraction(start, end)?
                    .map(|fraction| (fraction, ())))
            })?
            .is_some())
    }
}

pub(super) struct ProbeBounds {
    mins: DVec3,
    maxs: DVec3,
}

impl ShadowIndex<ProbeBounds> {
    pub(super) fn contains_point(
        &self,
        point: DVec3,
        consume: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<bool, String> {
        Ok(self
            .visit_bounds(point, point, consume, &mut |_, _| {
                Ok(ControlFlow::Break(()))
            })?
            .is_break())
    }
}

impl ShadowObject for ProbeBounds {
    const MAX_OBJECTS: usize = source_formats::bsp::MAX_STATIC_PROPS;

    fn bounds(&self) -> (DVec3, DVec3) {
        (self.mins, self.maxs)
    }

    fn work(&self) -> usize {
        1
    }

    fn intersects(&self, start: DVec3, end: DVec3) -> Result<bool, String> {
        if start != end {
            return Err("Prop probe bounds require a point query".into());
        }
        Ok(start.cmpge(self.mins).all() && start.cmple(self.maxs).all())
    }
}

pub(super) struct Prepared {
    pub shadows: ShadowIndex<PropTriangle>,
    pub bounds: ShadowIndex<ProbeBounds>,
    pub stats: Stats,
    pub allocations: Vec<Allocation>,
}

struct Buffers {
    triangles: Vec<PropTriangle>,
    bounds: Vec<ProbeBounds>,
    allocation: Allocation,
}

impl Buffers {
    fn new(props: usize, budget: &Budget<'_>) -> Result<Self, String> {
        if props > source_formats::bsp::MAX_STATIC_PROPS {
            return Err("Static-prop probe bounds exceed the prop allocation limit".into());
        }
        let triangles = if props == 0 { 0 } else { MAX_TRIANGLES };
        let bytes = ShadowIndex::<PropTriangle>::allocation_bytes(triangles)?
            .checked_add(ShadowIndex::<ProbeBounds>::allocation_bytes(props)?)
            .and_then(|bytes| bytes.checked_add(MAX_TRACKING_BYTES))
            .ok_or("Lighting prop shadow allocation size overflow")?;
        let allocation = budget.reserve_bytes(bytes)?;
        Ok(Self {
            triangles: Vec::with_capacity(triangles),
            bounds: Vec::with_capacity(props),
            allocation,
        })
    }
}

pub(super) struct Assets<'fs, 'tracking> {
    fs: &'fs GameFs,
    tracking: Option<&'tracking mut Tracker<'fs>>,
    material_sources: Option<&'fs crate::asset_sources::BuildMaterialSources>,
    bytes: usize,
    lookups: usize,
    textures: BTreeMap<String, Arc<alpha::Texture>>,
    alpha_bytes: usize,
    allocations: Vec<Allocation>,
}

impl<'fs, 'tracking> Assets<'fs, 'tracking> {
    pub(super) fn for_props(
        fs: &'fs GameFs,
        sources: Option<&'fs crate::asset_sources::BuildMaterialSources>,
        tracking: Option<&'tracking mut Tracker<'fs>>,
    ) -> Self {
        Self {
            fs,
            tracking,
            material_sources: sources,
            bytes: 0,
            lookups: 0,
            textures: BTreeMap::new(),
            alpha_bytes: 0,
            allocations: Vec::new(),
        }
    }

    pub(super) fn for_brushes(
        fs: &'fs GameFs,
        sources: &'fs crate::asset_sources::BuildMaterialSources,
    ) -> Self {
        Self::for_props(fs, Some(sources), None)
    }

    pub(super) fn into_allocations(self) -> Vec<Allocation> {
        self.allocations
    }

    pub(super) fn brush_material(
        &mut self,
        name: &str,
        budget: &mut Budget<'_>,
    ) -> Result<Material, String> {
        Material::load_with_reader(&source_formats::vmt::material_path(name), &mut |path| {
            self.read_brush_material(path, budget)
        })
        .map_err(|error| format!("Brush texture shadows material {name}: {error}"))?
        .ok_or_else(|| format!("Brush texture shadows material {name} was not found"))
    }

    pub(super) fn brush_cutout_material(
        &mut self,
        name: &str,
        budget: &mut Budget<'_>,
    ) -> Result<Material, String> {
        crate::brush_shadow_casters::validate_material_with_reader(
            name,
            &mut |path| self.read_brush_material(path, budget),
            true,
        )
        .map_err(|error| format!("Brush texture shadows material {name}: {error}"))
    }

    pub(super) fn brush_opaque_material(
        &mut self,
        name: &str,
        budget: &mut Budget<'_>,
    ) -> Result<Material, String> {
        crate::brush_shadow_casters::validate_material_with_reader(
            name,
            &mut |path| self.read_brush_material(path, budget),
            false,
        )
        .map_err(|error| format!("Material emission source {name}: {error}"))
    }

    fn read_brush_material(
        &mut self,
        path: &str,
        budget: &mut Budget<'_>,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let sources = self.material_sources.ok_or_else(|| {
            std::io::Error::other("Brush texture shadows is missing original material sources")
        })?;
        budget.consume(1).map_err(std::io::Error::other)?;
        self.lookups += 1;
        if self.lookups > MAX_MATERIAL_LOOKUPS {
            return Err(std::io::Error::other(
                "Brush texture shadows exceeds 65,536 material lookups",
            ));
        }
        let remaining = MAX_ASSET_BYTES.checked_sub(self.bytes).ok_or_else(|| {
            std::io::Error::other("Brush texture shadows byte accounting overflow")
        })?;
        let maximum = MAX_MATERIAL_BYTES.min(remaining);
        let asset = sources.retained(path)?.ok_or_else(|| {
            std::io::Error::other(format!(
                "{path}: original material dependency was not retained"
            ))
        })?;
        let bytes = asset.bytes();
        if bytes.len() > maximum {
            return Err(std::io::Error::other(format!(
                "{path}: retained material exceeds its {maximum} byte limit"
            )));
        }
        budget
            .consume(bytes.len().div_ceil(64))
            .map_err(std::io::Error::other)?;
        self.allocations.push(
            budget
                .reserve_bytes(bytes.len())
                .map_err(std::io::Error::other)?,
        );
        self.bytes += bytes.len();
        Ok(Some(bytes.to_vec()))
    }

    pub(in crate::lighting) fn read(
        &mut self,
        path: &str,
        budget: &mut Budget<'_>,
    ) -> Result<Vec<u8>, String> {
        let limit = source_formats::mdl::MAX_MODEL_BYTES.min(MAX_ASSET_BYTES - self.bytes);
        let data = if let Some(tracking) = &mut self.tracking {
            tracking.read(path, limit, budget)?
        } else if let Some(sources) = self.material_sources {
            budget.consume(1)?;
            let data = sources
                .read_asset(self.fs, path, limit)
                .map_err(|error| format!("{path}: {error}"))?;
            if let Some(data) = &data {
                budget.consume(data.bytes().len().div_ceil(64))?;
                self.allocations
                    .push(budget.reserve_bytes(data.bytes().len())?);
            }
            data.map(|asset| asset.bytes().to_vec())
        } else {
            return Err("Static-prop shadows are missing original asset sources".into());
        }
        .ok_or_else(|| format!("Static-prop shadow asset {path} was not found"))?;
        self.bytes += data.len();
        Ok(data)
    }

    fn model(&mut self, path: &str, budget: &mut Budget<'_>) -> Result<Model, String> {
        let stem = path
            .strip_suffix(".mdl")
            .ok_or("Static-prop model must end in .mdl")?;
        let mdl = self.read(path, budget)?;
        let vvd = self.read(&format!("{stem}.vvd"), budget)?;
        let vtx = self.read(&format!("{stem}.dx90.vtx"), budget)?;
        budget.consume(1)?;
        let model = Model::parse(&mdl, &vvd, &vtx)
            .map_err(|error| format!("Static-prop shadow model {path}: {error}"))?;
        budget.consume(
            model.vertices.len()
                + model
                    .parts
                    .iter()
                    .map(|part| part.indices.len())
                    .sum::<usize>(),
        )?;
        Ok(model)
    }

    fn material(
        &mut self,
        model: &Model,
        index: usize,
        exact: bool,
        budget: &mut Budget<'_>,
    ) -> Result<Option<(String, Material)>, String> {
        let name = &model.materials[index];
        let name = name.strip_suffix(".vmt").unwrap_or(name);
        for candidate in
            source_formats::model::material_candidates(name, &model.material_directories)
        {
            budget.consume(1)?;
            self.lookups += 1;
            if self.lookups > MAX_MATERIAL_LOOKUPS {
                return Err(
                    "Static-prop shadow material lookup exceeds its 65,536 lookup limit".into(),
                );
            }
            let path = source_formats::vmt::material_path(&candidate);
            let mut terminal = false;
            let mut opaque_contract = None;
            let material = Material::load_with_reader(&path, &mut |path| {
                let data = self
                    .read_material(path, budget)
                    .map_err(std::io::Error::other)?;
                if exact && let Some(data) = &data {
                    budget
                        .consume(data.len().div_ceil(64) + 1)
                        .map_err(std::io::Error::other)?;
                    let _parsed = budget
                        .reserve_bytes(MAX_MATERIAL_BYTES * 128)
                        .map_err(std::io::Error::other)?;
                    terminal |= crate::brush_shadow_casters::static_material_raw(
                        path,
                        data,
                        &["vertexlitgeneric", "unlitgeneric"],
                    )?;
                    if let Err(error) = crate::static_prop_assets::material_dependency(path, data) {
                        opaque_contract.get_or_insert_with(|| error.to_string());
                    }
                }
                Ok(data)
            })
            .map_err(|error| format!("Static-prop shadow material {candidate}: {error}"))?;
            if let Some(material) = material {
                if exact
                    && (!terminal
                        || (!(material.alpha_test() || material.translucent())
                            && (opaque_contract.is_some()
                                || material.shader != "vertexlitgeneric"
                                || needs_material_warning(&material))))
                {
                    return Err(format!(
                        "Exact emission prop material {path} requires checked original plain opaque VertexLitGeneric/Patch or supported static texture-alpha material: {}",
                        opaque_contract
                            .as_deref()
                            .unwrap_or("unsupported effective material")
                    ));
                }
                return Ok(Some((path, material)));
            }
        }
        Ok(None)
    }

    pub(in crate::lighting) fn read_material(
        &mut self,
        path: &str,
        budget: &mut Budget<'_>,
    ) -> Result<Option<Vec<u8>>, String> {
        if let Some(tracking) = &mut self.tracking {
            return tracking.read(path, MAX_MATERIAL_BYTES, budget);
        }
        budget.consume(1)?;
        let sources = self
            .material_sources
            .ok_or("Static-prop shadows are missing original asset sources")?;
        let asset = sources
            .read_asset(self.fs, path, MAX_MATERIAL_BYTES)
            .map_err(|error| format!("{path}: {error}"))?;
        if let Some(asset) = &asset {
            budget.consume(asset.bytes().len().div_ceil(64))?;
            self.allocations
                .push(budget.reserve_bytes(asset.bytes().len())?);
        }
        Ok(asset.map(|asset| asset.bytes().to_vec()))
    }
}

fn needs_material_warning(material: &Material) -> bool {
    !matches!(
        material.shader.as_str(),
        "vertexlitgeneric" | "unlitgeneric" | "lightmappedgeneric"
    ) || material.translucent()
        || material.alpha_test()
        || material
            .get("$alpha")
            .is_some_and(|value| value.trim().parse::<f64>().is_ok_and(|alpha| alpha < 1.0))
        || material
            .get("$additive")
            .is_some_and(|value| value.trim() != "0")
        || !material.blocks.is_empty()
}

fn exact_source(entity: &Entity, prop: &StaticProp, path: &str) -> Result<(), String> {
    let model = crate::static_props::model_path(entity)?;
    let skin = crate::static_props::skin(entity)?;
    let origin = crate::static_props::origin(entity)?;
    let angles = map_core::query::native_model_angles(entity)?;
    if model != path
        || skin != prop.skin
        || origin.to_array().map(|value| value as f32) != prop.origin
        || angles.to_array().map(|value| value as f32) != prop.angles
    {
        return Err(
            "Exact emission prop record differs from its original source model, skin or pose"
                .into(),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append(
    model: &Model,
    prop: &StaticProp,
    owner: u32,
    materials: &BTreeMap<usize, ShadowMaterial>,
    source: Option<(&Entity, &str)>,
    triangles: &mut Vec<PropTriangle>,
    budget: &mut Budget<'_>,
) -> Result<usize, String> {
    let pose = PropPose::new(prop);
    let mut degenerate = 0;
    let mut primitive = 0;
    let skin = model
        .skins
        .get(prop.skin as usize)
        .ok_or("Static-prop shadow skin is unavailable")?;
    for part in model.parts_for_body(0) {
        let material = *skin
            .get(part.material)
            .ok_or("Static-prop shadow skin material is unavailable")?;
        let exact = if let Some((entity, path)) = source {
            let material_path = &materials
                .get(&material)
                .and_then(|material| material.exact.as_ref())
                .ok_or("Exact emission prop primitive lacks its selected original material")?
                .path;
            let allocation = budget.reserve_bytes(
                size_of::<ExactPropSource>()
                    + 2 * size_of::<usize>()
                    + path.len()
                    + material_path.len(),
            )?;
            Some(Arc::new(ExactPropSource {
                model: path.to_owned(),
                material: material_path.clone(),
                material_index: material,
                entity: entity.id,
                owner,
                skin: prop.skin,
                _allocation: allocation,
            }))
        } else {
            None
        };
        for indices in part.indices.as_chunks::<3>().0 {
            budget.consume(4)?;
            let identity = PropPrimitive {
                owner,
                triangle: primitive,
            };
            primitive += 1;
            let points =
                pose.points(indices.map(|index| model.vertices[index as usize].position))?;
            if (points[1] - points[0])
                .cross(points[2] - points[0])
                .length_squared()
                == 0.0
            {
                if source.is_some() {
                    return Err(
                        "Exact emission refuses a collapsed original static-prop primitive".into(),
                    );
                }
                degenerate += 1;
                continue;
            }
            if triangles.len() >= MAX_TRIANGLES {
                return Err("Static-prop shadows exceed the 262,144 world-space triangle limit; disable shadows on unnecessary props".into());
            }
            let mut triangle = PropTriangle::new(points, identity)?;
            triangle.exact = exact.clone();
            if let Some(alpha) = materials
                .get(&material)
                .and_then(|material| material.alpha.as_ref())
            {
                let coordinates = indices.map(|index| {
                    DVec2::from_array(model.vertices[index as usize].uv.map(f64::from))
                });
                triangle.alpha = Some((Arc::clone(alpha), coordinates));
            }
            triangles.push(triangle);
        }
    }
    Ok(degenerate)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    bsp: &Bsp,
    vmf: &Vmf,
    prop_sources: &[usize],
    mut assets: Assets<'_, '_>,
    generate_reflections: bool,
    colored: bool,
    declarations: Option<&super::emission::Declarations>,
    report: &mut Report,
    budget: &mut Budget<'_>,
) -> Result<Prepared, String> {
    let mut triangles = Vec::new();
    let mut probe_bounds = Vec::new();
    let mut stats = Stats::default();
    let mut allocations = Vec::new();
    let start_work = budget.work();
    let exact = declarations.is_some_and(super::emission::Declarations::exact_visibility);
    let props = bsp.static_props().map_err(|error| error.to_string())?;
    if exact && props.is_none() && !prop_sources.is_empty() {
        return Err("Exact emission prop source ordinals exist without native records".into());
    }
    if let Some(props) = props {
        let entities: Vec<_> = vmf
            .entities
            .iter()
            .filter(|entity| {
                !entity.hidden
                    && entity
                        .classname()
                        .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
            })
            .collect();
        if entities.len() != props.props.len() {
            return Err("Static-prop shadow source records do not match emitted props".into());
        }
        if exact
            && (prop_sources.len() != props.props.len()
                || entities
                    .iter()
                    .zip(prop_sources)
                    .any(|(entity, source)| entity.id as usize != *source))
        {
            return Err(
                "Exact emission prop emitted-source ordinals do not match original entities".into(),
            );
        }
        stats.disabled = props
            .props
            .iter()
            .filter(|prop| prop.flags & NO_SHADOW != 0)
            .count();
        let shadow_props = props.props.len() - stats.disabled;
        if shadow_props > 0 {
            let buffers = Buffers::new(shadow_props, budget)?;
            triangles = buffers.triangles;
            probe_bounds = buffers.bounds;
            allocations.push(buffers.allocation);
        }
        let mut by_model = vec![Vec::new(); props.models.len()];
        for (index, prop) in props.props.iter().enumerate() {
            budget.consume(1)?;
            if prop.flags & NO_SHADOW == 0 {
                by_model[usize::from(prop.model)].push(index);
            }
        }
        for (model_index, instances) in by_model
            .iter()
            .enumerate()
            .filter(|(_, instances)| !instances.is_empty())
        {
            budget.consume(1)?;
            let path = props
                .model_name(model_index)
                .map_err(|error| error.to_string())?;
            let first = entities[instances[0]];
            let model = match assets.model(path, budget) {
                Ok(model) => model,
                Err(message) => {
                    budget.consume(0)?;
                    report.diagnostics.push(Diagnostic::error(
                        message,
                        Some(format!("entity:{}", first.id)),
                        first.origin(),
                    ));
                    return Err("Static-prop mesh shadow preparation failed".into());
                }
            };
            let texture_shadows = model.header.flags & CAST_TEXTURE_SHADOWS != 0
                || declarations.is_some_and(|input| input.forces_texture_shadow(path));
            stats.models += 1;
            let mut materials = BTreeMap::new();
            let mut reflective_materials = BTreeSet::new();
            for &index in instances {
                let entity = entities[index];
                let prop = &props.props[index];
                let result = (|| {
                    if exact {
                        budget.consume(vmf.entities.len())?;
                        if vmf
                            .entities
                            .iter()
                            .filter(|candidate| candidate.id == entity.id)
                            .count()
                            != 1
                        {
                            return Err(
                                "Exact emission prop original source identity is ambiguous".into(),
                            );
                        }
                        exact_source(entity, prop, path)?;
                    }
                    let skin = model
                        .skins
                        .get(prop.skin as usize)
                        .ok_or("Static-prop shadow skin is unavailable")?;
                    let mut reflection_material = None;
                    for part in model.parts_for_body(0) {
                        budget.consume(1)?;
                        let material = *skin
                            .get(part.material)
                            .ok_or("Static-prop shadow skin material is unavailable")?;
                        if let std::collections::btree_map::Entry::Vacant(entry) =
                            materials.entry(material)
                        {
                            let loaded = assets.material(&model, material, exact, budget)?;
                            if let Some((name, material)) = &loaded
                                && material.translucent()
                            {
                                model
                                    .header
                                    .require_transparency()
                                    .map_err(|error| format!("{path}: {name}: {error}"))?;
                            }
                            let exact_material = if exact {
                                let name = &loaded.as_ref().ok_or_else(|| format!(
                                    "Exact emission prop original material {} was not found", model.materials[material]
                                ))?.0;
                                let allocation = budget
                                    .reserve_bytes(size_of::<ExactMaterial>() + name.len())?;
                                Some(ExactMaterial {
                                    path: name.clone(),
                                    _allocation: allocation,
                                })
                            } else {
                                None
                            };
                            if !generate_reflections
                                && loaded.as_ref().is_some_and(|(_, material)| {
                                    material.get("$envmap").is_some_and(|value| {
                                        value.trim().eq_ignore_ascii_case("env_cubemap")
                                    })
                                })
                            {
                                reflective_materials.insert(material);
                            }
                            if let Some((name, material)) = &loaded
                                && material.shader == "refract"
                            {
                                return Err(format!(
                                    "{path}: {name} refracts the live scene and has no baked shadow coverage. Set Disable Shadows to Yes on this prop."
                                ));
                            }
                            let cutout = if texture_shadows {
                                let (_, loaded) = loaded.as_ref().ok_or_else(|| format!(
                                    "{path}: requested texture-shadow material {} was not found", model.materials[material]
                                ))?;
                                alpha::prepare(loaded, &mut assets, budget, colored).map_err(
                                    |error| {
                                        format!(
                                            "{path}: texture-shadow material {}: {error}",
                                            model.materials[material]
                                        )
                                    },
                                )?
                            } else {
                                if exact
                                    && loaded.as_ref().is_some_and(|(_, material)| {
                                        material.alpha_test() || material.translucent()
                                    })
                                {
                                    return Err(format!(
                                        "{path}: exact texture-alpha shadows require $casttextureshadows or forcetextureshadow in the emission file"
                                    ));
                                }
                                match loaded {
                                Some((_, material)) if !needs_material_warning(&material) => {}
                                Some(_) => report.diagnostics.push(Diagnostic::warning(
                                    format!("{path}: its baked shadow is solid. See-through parts, special shaders and animated materials are not taken into account"),
                                    Some(format!("entity:{}", entity.id)), entity.origin())),
                                None => report.diagnostics.push(Diagnostic::warning(
                                    format!("{path}: material {} was not found, so its baked shadow is solid", model.materials[material]),
                                    Some(format!("entity:{}", entity.id)), entity.origin())),
                                }
                                None
                            };
                            if cutout.is_some() {
                                stats.alpha_materials += 1;
                            }
                            entry.insert(ShadowMaterial {
                                alpha: cutout,
                                exact: exact_material,
                            });
                        }
                        if reflective_materials.contains(&material) {
                            reflection_material.get_or_insert(material);
                        }
                    }
                    if let Some(material) = reflection_material {
                        report.diagnostics.push(Diagnostic::warning(
                            format!("{path}: material {} declares $envmap env_cubemap, but Generate reflections is disabled. Review or place env_cubemap samples and enable Generate reflections in Build settings to capture map-local reflections", model.materials[material]),
                            Some(format!("entity:{}", entity.id)),
                            entity.origin(),
                        ).with_code(crate::DiagnosticCode::ReflectionsDisabled));
                    }
                    let before = triangles.len();
                    let degenerate = append(
                        &model,
                        prop,
                        index as u32,
                        &materials,
                        exact.then_some((entity, path)),
                        &mut triangles,
                        budget,
                    )?;
                    if triangles.len() > before {
                        budget.consume(triangles.len() - before)?;
                        let mut mins = DVec3::splat(f64::INFINITY);
                        let mut maxs = DVec3::splat(f64::NEG_INFINITY);
                        for triangle in &triangles[before..] {
                            let (low, high) = triangle.bounds();
                            mins = mins.min(low);
                            maxs = maxs.max(high);
                        }
                        probe_bounds.push(ProbeBounds { mins, maxs });
                        stats.props += 1;
                    }
                    if degenerate > 0 {
                        report.diagnostics.push(Diagnostic::warning(
                            format!("{path}: ignored {degenerate} collapsed shadow triangles"),
                            Some(format!("entity:{}", entity.id)),
                            entity.origin(),
                        ));
                    }
                    Ok::<_, String>(())
                })();
                if let Err(message) = result {
                    budget.consume(0)?;
                    report.diagnostics.push(Diagnostic::error(
                        message,
                        Some(format!("entity:{}", entity.id)),
                        entity.origin(),
                    ));
                    return Err("Static-prop mesh shadow preparation failed".into());
                }
            }
        }
        stats.alpha_textures = assets.textures.len();
        stats.alpha_bytes = assets.alpha_bytes;
        allocations.append(&mut assets.allocations);
    }
    stats.triangles = triangles.len();
    stats.alpha_triangles = triangles
        .iter()
        .filter(|triangle| triangle.alpha.is_some())
        .count();
    let index = ShadowIndex::new(triangles, &mut |amount| budget.consume(amount))?;
    let probe_bounds = ShadowIndex::new(probe_bounds, &mut |amount| budget.consume(amount))?;
    stats.work = budget.work() - start_work;
    if stats.props > 0 {
        report.diagnostics.push(Diagnostic::info(format!("Static-prop mesh shadows: {} props, {} models, {} LOD0 triangles; {} props disable shadows. {} triangles use {} alpha-texture materials and {} textures ({} decoded alpha bytes). Two-sided opaque, cutout and requested translucent triangles attenuate direct, sky, bounced and ambient rays. Texture shadows use mip0 nearest texels; translucent coverage adds and saturates per intersected triangle. Animated props are unsupported", stats.props, stats.models, stats.triangles, stats.disabled, stats.alpha_triangles, stats.alpha_materials, stats.alpha_textures, stats.alpha_bytes), None, None));
    }
    Ok(Prepared {
        shadows: index,
        bounds: probe_bounds,
        stats,
        allocations,
    })
}
