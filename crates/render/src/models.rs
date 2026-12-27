use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc, RwLock, RwLockReadGuard,
    atomic::{AtomicUsize, Ordering},
};

use glam::{DMat3, DQuat, DVec3};
use map_core::{
    ObjectId,
    query::{Hit, Ray, source_angle_rotation},
};
use sha2::{Digest, Sha256};
use source_formats::{
    gamefs::{AssetOrigin, GameFs, MountedAsset},
    model::{Model, RigidAnimation},
    vmf::Entity,
};

mod fx;
mod pose;

pub use fx::{FxShape, FxWarp};

const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
const MAX_TANGENT_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 128;
const MAX_MATERIAL_LOOKUPS: usize = 65_536;
const MAX_MATERIAL_ERROR_CHARS: usize = 1024;
const MATERIAL_BINDING_RESERVE_BYTES: usize = MAX_MATERIAL_ERROR_CHARS * 4;
const MATERIAL_BINDINGS_ERROR: &str = "Model material state was interrupted; reload models";
pub const MAX_SCENE_VERTICES: usize = 1_000_000;
pub const MAX_SCENE_INDICES: usize = 6_000_000;
pub use source_formats::mdl::model_path;
pub use source_formats::model_scale::{
    MAX_MODEL_SCALE, MAX_MODEL_SCALE_TEXT_BYTES, MIN_MODEL_SCALE, scale, scale_editable,
};
pub use source_formats::render_color::appearance;

#[derive(Debug, PartialEq)]
struct IncludedModel {
    path: String,
    origin: AssetOrigin,
    digest: [u8; 32],
}

fn read_limited(fs: &GameFs, path: &str, remaining: usize) -> std::io::Result<MountedAsset> {
    fs.read_asset_limited(path, remaining)
        .map_err(|error| std::io::Error::new(error.kind(), format!("Model asset {path}: {error}")))?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Model asset {path} was not found"),
            )
        })
}

pub enum AnimationStart {
    Initial(BTreeMap<String, f64>),
    Transition { from: String, seconds: f64 },
}

#[derive(Debug)]
pub struct Asset {
    pub path: String,
    pub model: Model,
    pub(crate) tangents: Result<Box<[[f32; 4]]>, Cow<'static, str>>,
    materials: RwLock<Result<Vec<String>, String>>,
    material_bytes: AtomicUsize,
    source_identity: Option<[u8; 32]>,
    included: Vec<IncludedModel>,
    pose_key: Option<[u8; 32]>,
    pose_source: Option<([u8; 32], AssetOrigin)>,
    pub source_origins: Option<[AssetOrigin; 3]>,
}

#[derive(Debug)]
pub struct MaterialBindings<'a>(RwLockReadGuard<'a, Result<Vec<String>, String>>);

impl std::ops::Deref for MaterialBindings<'_> {
    type Target = [String];

    fn deref(&self) -> &Self::Target {
        match &*self.0 {
            Ok(materials) => materials,
            Err(_) => unreachable!(),
        }
    }
}

fn material_binding_bytes(materials: &Result<Vec<String>, String>) -> usize {
    match materials {
        Ok(materials) => {
            materials.capacity() * std::mem::size_of::<String>()
                + materials.iter().map(String::capacity).sum::<usize>()
        }
        Err(error) => error.capacity(),
    }
    .max(MATERIAL_BINDING_RESERVE_BYTES)
}

impl Asset {
    fn new(
        path: String,
        model: Model,
        tangents: Result<Box<[[f32; 4]]>, Cow<'static, str>>,
        materials: Result<Vec<String>, String>,
    ) -> Self {
        let material_bytes = AtomicUsize::new(material_binding_bytes(&materials));
        Self {
            path,
            model,
            tangents,
            materials: RwLock::new(materials),
            material_bytes,
            source_identity: None,
            included: Vec::new(),
            pose_key: None,
            pose_source: None,
            source_origins: None,
        }
    }

    pub fn materials(&self) -> Result<MaterialBindings<'_>, String> {
        let materials = self
            .materials
            .read()
            .map_err(|_| MATERIAL_BINDINGS_ERROR.to_owned())?;
        if let Err(error) = &*materials {
            return Err(error.clone());
        }
        Ok(MaterialBindings(materials))
    }

    fn same_model_source(&self, other: &Self) -> bool {
        self.source_identity == other.source_identity
            && self.source_origins == other.source_origins
            && self.included == other.included
            && self.model.attachment_error == other.model.attachment_error
    }

    pub fn source_identity(&self) -> Option<[u8; 32]> {
        self.source_identity
    }

    pub fn physics_identity(&self) -> Option<[u8; 32]> {
        self.pose_source.as_ref().map(|source| source.0)
    }

    pub fn verify_source(&self, fs: &GameFs) -> Result<(), String> {
        self.verified_source_files(fs).map(|_| ())
    }

    pub fn rigid_animation(
        &self,
        fs: &GameFs,
        sequence: &str,
        start: &AnimationStart,
    ) -> Result<RigidAnimation, String> {
        let [mdl, vvd, _] = self.verified_source_files(fs)?;
        match start {
            AnimationStart::Initial(poses) => {
                RigidAnimation::parse(&mdl.data, &vvd.data, sequence, poses)
            }
            AnimationStart::Transition { from, seconds } => {
                RigidAnimation::transition(&mdl.data, &vvd.data, from, *seconds, sequence)
            }
        }
        .map_err(|error| format!("{}: {error}", self.path))
    }

    pub fn rigid_animation_sequences(&self, fs: &GameFs) -> Result<Vec<String>, String> {
        let [mdl, _, _] = self.verified_source_files(fs)?;
        RigidAnimation::sequence_names(&mdl.data).map_err(|error| format!("{}: {error}", self.path))
    }

    fn verified_source_files(&self, fs: &GameFs) -> Result<[MountedAsset; 3], String> {
        if let Some(error) = &self.model.attachment_error {
            return Err(error.clone());
        }
        let stem = self.path.strip_suffix(".mdl").unwrap();
        let mdl = read(fs, &self.path)?;
        let vvd = read(fs, &format!("{stem}.vvd"))?;
        let vtx = read(fs, &format!("{stem}.dx90.vtx"))?;
        if self.source_identity != Some(source_identity(&mdl.data, &vvd.data, &vtx.data))
            || self.source_origins.as_ref().is_none_or(|origins| {
                origins
                    .iter()
                    .zip([&mdl.origin, &vvd.origin, &vtx.origin])
                    .any(|(a, b)| a != b)
            })
        {
            return Err(
                "Model sources changed since loading; Reload models and choose again".into(),
            );
        }
        if let Some(expected) = &self.pose_source {
            let phy = read_physics(fs, stem)?;
            if expected.0 != physics_identity(&phy.data) || expected.1 != phy.origin {
                return Err("Ragdoll physics changed since loading. Reload models".into());
            }
        }
        let mut remaining = source_formats::mdl::MAX_MODEL_BYTES;
        for include in &self.included {
            let source =
                read_limited(fs, &include.path, remaining).map_err(|error| error.to_string())?;
            remaining -= source.data.len();
            if source.origin != include.origin
                || <[u8; 32]>::from(Sha256::digest(&source.data)) != include.digest
            {
                return Err(format!(
                    "Included model {} changed since loading. Reload models",
                    include.path
                ));
            }
        }
        Ok([mdl, vvd, vtx])
    }

    pub fn memory_bytes(&self) -> usize {
        self.geometry_bytes() + self.tangent_bytes()
    }

    pub fn geometry_bytes(&self) -> usize {
        self.geometry_bytes_with(self.material_bytes.load(Ordering::Relaxed))
    }

    fn tangent_bytes(&self) -> usize {
        match &self.tangents {
            Ok(tangents) => std::mem::size_of_val(tangents.as_ref()),
            Err(Cow::Owned(error)) => error.capacity(),
            Err(Cow::Borrowed(_)) => 0,
        }
    }

    fn geometry_bytes_with(&self, material_bytes: usize) -> usize {
        self.model.memory_bytes() + std::mem::size_of::<Self>() - std::mem::size_of::<Model>()
            + 2 * std::mem::size_of::<usize>()
            + self.path.capacity()
            + self.included.capacity() * std::mem::size_of::<IncludedModel>()
            + self
                .included
                .iter()
                .map(|model| model.path.capacity() + origin_bytes(&model.origin))
                .sum::<usize>()
            + self
                .pose_source
                .as_ref()
                .map_or(0, |(_, origin)| origin_bytes(origin))
            + material_bytes
            + self
                .source_origins
                .as_ref()
                .map_or(0, |origins| origins.iter().map(origin_bytes).sum::<usize>())
    }
}

fn origin_bytes(origin: &AssetOrigin) -> usize {
    match origin {
        AssetOrigin::Directory { mount, file } => mount.capacity() + file.capacity(),
        AssetOrigin::Vpk { index, files } => {
            index.capacity()
                + files.capacity() * std::mem::size_of::<std::path::PathBuf>()
                + files
                    .iter()
                    .map(std::path::PathBuf::capacity)
                    .sum::<usize>()
        }
    }
}

struct Entry {
    result: Result<Arc<Asset>, String>,
    used: u64,
    bytes: usize,
    material_bindings: bool,
}

#[derive(Default)]
pub struct Library {
    entries: BTreeMap<(String, Option<[u8; 32]>), Entry>,
    serial: u64,
    generation: u64,
    reload_generation: u64,
    bytes: usize,
}

pub fn skin(entity: &Entity) -> Result<usize, String> {
    entity.properties.unique("skin")?.map_or(Ok(0), |value| {
        value
            .parse::<usize>()
            .map_err(|_| "Model skin must be a nonnegative integer".into())
    })
}

pub fn body(entity: &Entity) -> Result<u32, String> {
    let body = entity.properties.unique("body")?.map_or(Ok(0), |value| {
        value
            .parse::<u32>()
            .map_err(|_| "Model body must be a nonnegative native integer")
    })?;
    if body > i32::MAX as u32 {
        return Err("Model body must fit a nonnegative native integer".into());
    }
    Ok(body)
}

fn read(fs: &GameFs, path: &str) -> Result<MountedAsset, String> {
    read_limited(fs, path, source_formats::mdl::MAX_MODEL_BYTES).map_err(|error| error.to_string())
}

pub fn physics_identity(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn source_identity(mdl: &[u8], vvd: &[u8], vtx: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    for bytes in [mdl, vvd, vtx] {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    digest.finalize().into()
}

struct Ragdoll {
    key: [u8; 32],
    rotation: DQuat,
    angles: Vec<DVec3>,
}

impl Ragdoll {
    fn read(entity: &Entity) -> Result<Option<Self>, String> {
        let Some(angles) = map_core::ragdoll::overrides(entity)? else {
            return Ok(None);
        };
        if !source_formats::model_scale::is_unit_f64(entity)? {
            return Err("Posed ragdolls require unit model scale".into());
        }
        let orientation = map_core::query::native_model_angles(entity)?;
        let mut hash = Sha256::new();
        for vector in std::iter::once(&orientation).chain(&angles) {
            for value in vector.to_array() {
                hash.update(value.to_le_bytes());
            }
        }
        Ok(Some(Self {
            key: hash.finalize().into(),
            rotation: source_angle_rotation(orientation),
            angles,
        }))
    }
}

fn read_physics(fs: &GameFs, stem: &str) -> Result<MountedAsset, String> {
    let path = format!("{stem}.phy");
    fs.read_asset_limited(&path, source_formats::model::MAX_PHY_BYTES)
        .map_err(|error| format!("{path}: {error}"))?
        .ok_or_else(|| format!("Physics asset {path} was not found"))
}

fn load(
    fs: &GameFs,
    path: &str,
    material_bindings: bool,
    pose: Option<&Ragdoll>,
) -> Result<Asset, String> {
    let stem = path.strip_suffix(".mdl").unwrap();
    let mdl = read(fs, path)?;
    source_formats::mdl::ModelHeader::parse(&mdl.data)
        .map_err(|error| format!("{path}: {error}"))?;
    let vvd = read(fs, &format!("{stem}.vvd"))?;
    let vtx = read(fs, &format!("{stem}.dx90.vtx"))?;
    let mut pose_source = None;
    let physics_pose = if let Some(pose) = pose {
        let phy = read_physics(fs, stem)?;
        let rig = source_formats::model::PhysicsRig::read(&mdl.data, &phy.data)
            .map_err(|error| format!("{stem}.phy: {error}"))?;
        let mut frames = map_core::ragdoll::frames(&rig, DVec3::ZERO, &pose.angles)?;
        let local = glam::DAffine3::from_quat(pose.rotation.inverse());
        for frame in &mut frames {
            *frame = local * *frame;
        }
        pose_source = Some((physics_identity(&phy.data), phy.origin));
        Some((rig, frames))
    } else {
        None
    };
    let mut included = Vec::new();
    let (model, tangents) = Model::parse_preview(
        &mdl.data,
        &vvd.data,
        &vtx.data,
        physics_pose
            .as_ref()
            .map(|(rig, frames)| (rig, frames.as_slice())),
        |path, remaining| {
            let source = read_limited(fs, path, remaining)?;
            included.push(IncludedModel {
                path: path.to_owned(),
                origin: source.origin,
                digest: Sha256::digest(&source.data).into(),
            });
            Ok(source.data)
        },
    )
    .map_err(|error| format!("{path}: {error}"))?;
    let tangents = tangents
        .map_err(|error| Cow::Owned(error.chars().take(MAX_MATERIAL_ERROR_CHARS).collect()));
    let materials = if material_bindings {
        resolve_materials(fs, path, &model)
    } else {
        Err("Flat editor guide does not request material bindings".into())
    };
    let mut asset = Asset::new(path.into(), model, tangents, materials);
    asset.source_identity = Some(source_identity(&mdl.data, &vvd.data, &vtx.data));
    asset.source_origins = Some([mdl.origin, vvd.origin, vtx.origin]);
    asset.included = included;
    asset.pose_key = pose.map(|p| p.key);
    asset.pose_source = pose_source;
    Ok(asset)
}

fn resolve_materials(fs: &GameFs, path: &str, model: &Model) -> Result<Vec<String>, String> {
    resolve_materials_checked(fs, model).map_err(|error| {
        format!("{path}: {error}")
            .chars()
            .take(MAX_MATERIAL_ERROR_CHARS)
            .collect()
    })
}

fn resolve_materials_checked(fs: &GameFs, model: &Model) -> Result<Vec<String>, String> {
    let mut materials = Vec::with_capacity(model.materials.len());
    let mut resolved = BTreeMap::<String, String>::new();
    let mut work = 0;
    for name in &model.materials {
        let name = name.strip_suffix(".vmt").unwrap_or(name);
        if let Some(path) = resolved.get(name) {
            materials.push(path.clone());
            continue;
        }
        let candidates =
            source_formats::model::material_candidates(name, &model.material_directories);
        let mut path = None;
        for candidate in candidates {
            work += 1;
            if work > MAX_MATERIAL_LOOKUPS {
                return Err("Model material lookup exceeds its work limit".into());
            }
            if fs
                .contains(&format!("materials/{candidate}.vmt"))
                .map_err(|error| format!("Model material {candidate}: {error}"))?
            {
                path = Some(candidate);
                break;
            }
        }
        let path = path.ok_or_else(|| {
            format!("Material {name} was not found in the model's declared directories")
        })?;
        resolved.insert(name.to_owned(), path.clone());
        materials.push(path);
    }
    Ok(materials)
}

#[derive(Default)]
pub struct MaterialReloadReport {
    pub refreshed: usize,
    pub changed: usize,
    pub materials: Vec<String>,
    pub failures: Vec<(String, String)>,
}

impl Library {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn reload_generation(&self) -> u64 {
        self.reload_generation
    }

    pub fn get_verified(
        &mut self,
        fs: &GameFs,
        path: &str,
        expected: [u8; 32],
    ) -> Result<Arc<Asset>, String> {
        let path = model_path(path)?;
        let key = (path.clone(), None);
        if let Some(entry) = self.entries.get_mut(&key) {
            let matches = entry
                .result
                .as_ref()
                .is_ok_and(|asset| asset.source_identity == Some(expected));
            if matches {
                entry.material_bindings = false;
            } else {
                if entry
                    .result
                    .as_ref()
                    .is_ok_and(|asset| Arc::strong_count(asset) != 1)
                {
                    return Err("A cached model with older bytes is still in use; Reload models and compile again before preparing details".into());
                }
                self.bytes -= self.entries.remove(&key).unwrap().bytes;
                self.generation += 1;
            }
        }
        let asset = self.get(fs, &path)?;
        if asset.source_identity != Some(expected) {
            return Err("Model bytes changed during verified preview loading".into());
        }
        Ok(asset)
    }

    pub fn get(&mut self, fs: &GameFs, path: &str) -> Result<Arc<Asset>, String> {
        self.get_with_materials(fs, path, true, None)
    }

    pub fn check_cached_source(&self, asset: &Asset) -> Result<(), String> {
        let path = model_path(&asset.path)?;
        if asset.source_identity.is_none() || asset.source_origins.is_none() {
            return Err("Resolved model lacks its original source identity; Reload models and prepare again".into());
        }
        let Some(entry) = self.entries.get(&(path, asset.pose_key)) else {
            return Ok(());
        };
        if entry.result.as_ref().is_ok_and(|cached| {
            cached.same_model_source(asset) && cached.pose_source == asset.pose_source
        }) {
            Ok(())
        } else {
            Err("Cached model differs from the resolved original source; Reload models and prepare again".into())
        }
    }

    pub fn cached_error(&self, path: &str) -> Option<String> {
        let path = model_path(path).ok()?;
        self.entries
            .get(&(path, None))
            .and_then(|entry| entry.result.as_ref().err())
            .cloned()
    }

    pub fn get_geometry(&mut self, fs: &GameFs, path: &str) -> Result<Arc<Asset>, String> {
        self.get_with_materials(fs, path, false, None)
    }

    pub fn for_choice(
        &mut self,
        fs: &GameFs,
        asset: &Arc<Asset>,
        entity: &Entity,
    ) -> Result<Arc<Asset>, String> {
        let Some(pose) = Ragdoll::read(entity)? else {
            return Ok(asset.clone());
        };
        let posed = self.get_with_materials(fs, &asset.path, true, Some(&pose))?;
        if !asset.same_model_source(&posed) {
            return Err("The posed model source changed. Reload models and choose again".into());
        }
        Ok(posed)
    }

    pub fn get_for_entity(
        &mut self,
        fs: &GameFs,
        path: &str,
        entity: &Entity,
        material_bindings: bool,
    ) -> Result<Arc<Asset>, String> {
        self.get_with_materials(fs, path, material_bindings, Ragdoll::read(entity)?.as_ref())
    }

    fn get_with_materials(
        &mut self,
        fs: &GameFs,
        path: &str,
        material_bindings: bool,
        pose: Option<&Ragdoll>,
    ) -> Result<Arc<Asset>, String> {
        let path = model_path(path)?;
        self.serial = self.serial.wrapping_add(1);
        let key = (path.clone(), pose.map(|p| p.key));
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = self.serial;
            if material_bindings && !entry.material_bindings {
                if let Ok(asset) = &entry.result {
                    let mut materials = resolve_materials(fs, &path, &asset.model);
                    let mut bytes = asset.geometry_bytes_with(material_binding_bytes(&materials));
                    if self.bytes - entry.bytes + bytes > MAX_CACHE_BYTES {
                        materials =
                            Err("Model material resolution exceeds the cache budget".into());
                        bytes = asset.geometry_bytes_with(material_binding_bytes(&materials));
                    }
                    let material_bytes = material_binding_bytes(&materials);
                    *asset
                        .materials
                        .write()
                        .map_err(|_| MATERIAL_BINDINGS_ERROR)? = materials;
                    asset
                        .material_bytes
                        .store(material_bytes, Ordering::Relaxed);
                    self.bytes = self.bytes - entry.bytes + bytes;
                    entry.bytes = bytes;
                }
                entry.material_bindings = true;
            }
            return entry.result.clone();
        }
        let mut result = load(fs, &path, material_bindings, pose)
            .map_err(|error| error.chars().take(1024).collect::<String>());
        let bytes = result.as_ref().map_or(0, Asset::geometry_bytes);
        while self.entries.len() >= MAX_CACHE_ENTRIES || self.bytes + bytes > MAX_CACHE_BYTES {
            let candidate = self
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry
                        .result
                        .as_ref()
                        .map_or(true, |asset| Arc::strong_count(asset) == 1)
                })
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            let Some(candidate) = candidate else {
                return Err(
                    "Model asset cache budget is in use; this model remains a helper".into(),
                );
            };
            self.bytes -= self.entries.remove(&candidate).unwrap().bytes;
            self.generation += 1;
        }
        if let Ok(asset) = &mut result {
            let tangent_bytes = self
                .entries
                .values()
                .filter_map(|entry| entry.result.as_ref().ok())
                .map(|asset| asset.tangent_bytes())
                .sum::<usize>();
            if tangent_bytes + asset.tangent_bytes() > MAX_TANGENT_CACHE_BYTES {
                asset.tangents = Err(Cow::Borrowed(
                    "Model normal preview exceeds the 32 MiB tangent cache; reload models with fewer visible models",
                ));
            }
        }
        let result = result.map(Arc::new);
        self.bytes += bytes;
        self.generation += 1;
        self.entries.insert(
            key,
            Entry {
                result: result.clone(),
                used: self.serial,
                bytes,
                material_bindings,
            },
        );
        result
    }

    pub fn reload_materials(&mut self, fs: &GameFs) -> MaterialReloadReport {
        let mut report = MaterialReloadReport::default();
        let mut names = BTreeSet::new();
        for ((path, _), entry) in &mut self.entries {
            if !entry.material_bindings {
                continue;
            }
            let Ok(asset) = &entry.result else {
                continue;
            };
            report.refreshed += 1;
            let mut materials = resolve_materials(fs, path, &asset.model);
            let mut bytes = asset.geometry_bytes_with(material_binding_bytes(&materials));
            if self.bytes - entry.bytes + bytes > MAX_CACHE_BYTES {
                materials = Err("Model material resolution exceeds the cache budget".into());
                bytes = asset.geometry_bytes_with(material_binding_bytes(&materials));
            }
            let Ok(mut bindings) = asset.materials.write() else {
                report
                    .failures
                    .push((path.clone(), MATERIAL_BINDINGS_ERROR.into()));
                continue;
            };
            match &materials {
                Ok(materials) => names.extend(materials.iter().cloned()),
                Err(error) => report.failures.push((path.clone(), error.clone())),
            }
            if materials != *bindings {
                report.changed += 1;
                self.bytes = self.bytes - entry.bytes + bytes;
                entry.bytes = bytes;
                asset
                    .material_bytes
                    .store(material_binding_bytes(&materials), Ordering::Relaxed);
                *bindings = materials;
            }
        }
        report.materials = names.into_iter().collect();
        report
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.reload_generation += 1;
        self.entries.clear();
        self.bytes = 0;
    }
}

#[derive(Clone)]
pub struct Instance {
    pub id: ObjectId,
    pub draw_surface: bool,
    pub asset: Arc<Asset>,
    pub origin: DVec3,
    pub rotation: DQuat,
    pub scale: f32,
    pub skin: usize,
    pub body: u32,
    pub tint: [u8; 3],
    pub appearance: source_formats::render_color::ModelAppearance,
    helper_bounds: (DVec3, DVec3),
    preview_pose: Option<Arc<pose::PreviewPose>>,
    surface_fx: Option<fx::SurfaceFx>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshSurfaceHit {
    pub surface: map_core::query::SurfaceHit,
    pub part: usize,
    pub triangle: usize,
    pub vertex: u32,
    pub position: DVec3,
}

struct MeshTriangleHit {
    distance: f64,
    normal: DVec3,
    part: usize,
    triangle: usize,
    indices: [u32; 3],
}

impl Instance {
    pub fn compiled_detail(
        asset: Arc<Asset>,
        origin: [f32; 3],
        angles: [f32; 3],
    ) -> Result<Self, String> {
        if !asset.model.header.is_static_prop() || asset.model.skins.is_empty() {
            return Err("Compiled detail models require a static-prop asset with skin 0".into());
        }
        let origin = DVec3::from_array(origin.map(f64::from));
        let angles = DVec3::from_array(angles.map(f64::from));
        if !origin.is_finite() || !angles.is_finite() {
            return Err("Compiled detail model transforms must be finite".into());
        }
        Self {
            id: ObjectId::Entity(0),
            draw_surface: true,
            asset,
            origin,
            rotation: source_angle_rotation(angles.map(|v| v.rem_euclid(360.0))),
            scale: 1.0,
            skin: 0,
            body: 0,
            tint: [255; 3],
            appearance: source_formats::render_color::model_appearance(None, None, None)?,
            helper_bounds: map_core::query::point_entity_bounds(origin),
            preview_pose: None,
            surface_fx: None,
        }
        .checked_bounds()
    }

    pub fn new(entity: &Entity, asset: Arc<Asset>) -> Result<Self, String> {
        Self::with_appearance(entity, asset, true)
    }

    pub fn editor_guide(entity: &Entity, asset: Arc<Asset>) -> Result<Self, String> {
        let mut guide = Self::with_appearance(entity, asset, false)?;
        guide.rotation *= guide.asset.model.reference_facing().inverse();
        guide.checked_bounds()
    }

    fn with_appearance(entity: &Entity, asset: Arc<Asset>, authored: bool) -> Result<Self, String> {
        if asset.pose_key != Ragdoll::read(entity)?.map(|p| p.key) {
            return Err("This operation needs the mesh for the current ragdoll pose".into());
        }
        let tint = source_formats::render_color::model_tint(entity)?;
        let appearance = if authored {
            appearance(entity)?
        } else {
            source_formats::render_color::model_appearance(None, None, None)?
        };
        if entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
            && !asset.model.header.is_static_prop()
        {
            return Err("This model requires prop_dynamic, prop_physics or another compatible model entity; prop_static requires a static-prop asset".into());
        }
        let origin = entity
            .properties
            .unique("origin")?
            .and_then(source_formats::vmf::parse_vec3)
            .filter(|point| point.is_finite() && point.abs().max_element() <= 65536.0)
            .ok_or("Model origin must fit finite coordinates within ±65536")?;
        let scale = if authored {
            scale(entity)?
        } else if source_formats::model_scale::is_unit_f64(entity)? {
            1.0
        } else {
            return Err("Literal FGD model guides require modelscale 1".into());
        };
        let body = body(entity)?;
        if body != 0
            && entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case("prop_static"))
        {
            return Err("Static props require body 0; use prop_dynamic for bodygroups".into());
        }
        let skin = skin(entity)?;
        if skin >= asset.model.skins.len() {
            return Err("Model skin is outside the asset's skin families".into());
        }
        let angles = map_core::query::native_model_angles(entity)?;
        let instance = Self {
            id: ObjectId::Entity(entity.id),
            draw_surface: true,
            asset,
            origin,
            rotation: source_angle_rotation(angles.map(|v| v.rem_euclid(360.0))),
            scale,
            skin,
            body,
            tint,
            appearance,
            helper_bounds: map_core::query::entity_bounds(entity)
                .unwrap_or_else(|| map_core::query::point_entity_bounds(origin)),
            preview_pose: None,
            surface_fx: None,
        };
        instance.checked_bounds()
    }

    fn checked_bounds(self) -> Result<Self, String> {
        let (mins, maxs) = self.bounds();
        if !mins.is_finite()
            || !maxs.is_finite()
            || mins.abs().max_element().max(maxs.abs().max_element()) > 65536.0
        {
            return Err("Transformed model bounds must fit ±65536".into());
        }
        Ok(self)
    }

    pub fn point(&self, point: [f32; 3]) -> DVec3 {
        self.scaled_point(point, f64::from(self.scale))
    }

    fn scaled_point(&self, point: [f32; 3], scale: f64) -> DVec3 {
        self.origin + self.rotation * (DVec3::from_array(point.map(f64::from)) * scale)
    }

    pub fn bounds(&self) -> (DVec3, DVec3) {
        self.bounds_in_basis(DMat3::IDENTITY)
    }

    pub fn has_geometry(&self) -> bool {
        self.asset.model.bounds_for_body(self.body).is_some()
    }

    pub fn attachment(&self, index: usize) -> Option<glam::DAffine3> {
        let attachment = self.asset.model.attachments.get(index.checked_sub(1)?)?;
        let parent = if self.scale == 1.0 {
            glam::DAffine3::from_rotation_translation(self.rotation, self.origin)
        } else {
            glam::DAffine3::from_scale_rotation_translation(
                DVec3::splat(f64::from(self.scale)),
                self.rotation,
                self.origin,
            )
        };
        let local = if let Some(pose) = &self.preview_pose {
            *pose.bones.get(attachment.bone)? * attachment.transform
        } else {
            attachment.transform
        };
        let mut transform = parent * local;
        if attachment.world_aligned() {
            transform.matrix3 = DMat3::IDENTITY;
        }
        Some(transform)
    }

    pub fn bounds_in_basis(&self, basis: DMat3) -> (DVec3, DVec3) {
        let Some([mins, maxs]) = self.local_mesh_bounds() else {
            return transform_bounds(self.helper_bounds, |point| basis.transpose() * point);
        };
        let mut low = DVec3::splat(f64::INFINITY);
        let mut high = DVec3::splat(f64::NEG_INFINITY);
        for x in [mins[0], maxs[0]] {
            for y in [mins[1], maxs[1]] {
                for z in [mins[2], maxs[2]] {
                    let point = basis.transpose() * self.point([x, y, z]);
                    low = low.min(point);
                    high = high.max(point);
                }
            }
        }
        (low, high)
    }

    pub fn pick(&self, ray: &Ray) -> Option<Hit> {
        self.pick_surface(ray).map(|surface| surface.hit)
    }

    pub fn pick_surface(&self, ray: &Ray) -> Option<map_core::query::SurfaceHit> {
        self.pick_mesh_surface(ray).map(|hit| hit.surface)
    }

    pub fn pick_mesh_surface(&self, ray: &Ray) -> Option<MeshSurfaceHit> {
        let bounds = self.local_mesh_bounds()?;
        if !ray.origin.is_finite() {
            return None;
        }
        let world_ray = Ray {
            origin: ray.origin,
            direction: ray.direction.try_normalize()?,
        };
        let ray = &world_ray;
        let mut ray = Ray {
            origin: self.rotation.conjugate() * (ray.origin - self.origin),
            direction: self.rotation.conjugate() * ray.direction,
        };
        if self.scale != 1.0 {
            ray.origin /= f64::from(self.scale);
        }
        let model = &self.asset.model;
        if !map_core::query::ray_intersects_bounds(
            &ray,
            DVec3::from_array(bounds[0].map(f64::from)),
            DVec3::from_array(bounds[1].map(f64::from)),
        ) {
            return None;
        }
        let mut nearest: Option<MeshTriangleHit> = None;
        let vertices = self.vertices();
        for (part_id, part) in model.indexed_parts_for_body(self.body) {
            for (triangle, indices) in part.indices.as_chunks::<3>().0.iter().enumerate() {
                let points = std::array::from_fn(|axis| {
                    DVec3::from_array(vertices[indices[axis] as usize].position.map(f64::from))
                });
                if let Some(distance) = map_core::query::ray_triangle(&ray, points)
                    && nearest.as_ref().is_none_or(|old| distance < old.distance)
                {
                    let mut normal = self.rotation
                        * (points[2] - points[0])
                            .cross(points[1] - points[0])
                            .try_normalize()?;
                    if normal.dot(world_ray.direction) > 0.0 {
                        normal = -normal;
                    }
                    nearest = Some(MeshTriangleHit {
                        distance,
                        normal,
                        part: part_id,
                        triangle,
                        indices: *indices,
                    });
                }
            }
        }
        let MeshTriangleHit {
            distance,
            normal,
            part,
            triangle,
            indices,
        } = nearest?;
        let distance = if self.scale == 1.0 {
            distance
        } else {
            distance * f64::from(self.scale)
        };
        let point = world_ray.origin + world_ray.direction * distance;
        let vertex = indices.into_iter().min_by(|&a, &b| {
            self.point(vertices[a as usize].position)
                .distance_squared(point)
                .total_cmp(
                    &self
                        .point(vertices[b as usize].position)
                        .distance_squared(point),
                )
                .then_with(|| a.cmp(&b))
        })?;
        Some(MeshSurfaceHit {
            part,
            triangle,
            vertex,
            position: self.point(vertices[vertex as usize].position),
            surface: map_core::query::SurfaceHit {
                normal,
                terrain_vertex: None,
                hit: Hit {
                    object: self.id,
                    solid: None,
                    side: None,
                    distance,
                    point,
                },
            },
        })
    }
}

fn transform_bounds(bounds: (DVec3, DVec3), transform: impl Fn(DVec3) -> DVec3) -> (DVec3, DVec3) {
    let mut low = DVec3::splat(f64::INFINITY);
    let mut high = DVec3::splat(f64::NEG_INFINITY);
    for x in [bounds.0.x, bounds.1.x] {
        for y in [bounds.0.y, bounds.1.y] {
            for z in [bounds.0.z, bounds.1.z] {
                let point = transform(DVec3::new(x, y, z));
                low = low.min(point);
                high = high.max(point);
            }
        }
    }
    (low, high)
}
