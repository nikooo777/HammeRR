use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use glam::DVec3;
use map_core::{BrushGeometry, Document, ObjectId};
use source_formats::fgd::Catalog;
use source_formats::gamefs::GameFs;
use source_formats::vmf::{Entity, Solid, Vmf, parse_vec3};

use crate::{Control, Diagnostic, FileIdentity, FileStamp, Report};
use names::NameError;

mod bindings;
pub(crate) mod brush_models;
mod collapse;
mod cubemaps;
mod declarations;
mod editor_metadata;
mod entities;
mod expand;
mod extraction;
mod fog;
mod names;
mod occluders;
mod occurrences;
mod ordering;
pub(crate) mod outputs;
mod overlays;
mod props;
mod regions;
mod runtime;
mod spawns;
mod sprites;
mod targets;
mod terrain;
mod visclusters;

pub(crate) fn admit_static_prop(entity: &Entity) -> Result<(), String> {
    props::admit_root(entity)
}

pub use bindings::{unresolved_material, unresolved_parameter};
pub use brush_models::{is_model as is_brush_model, material_owners};
pub(crate) use collapse::custodied_origin as validate_origin_custody;
pub use collapse::{CollapseEntityKind, collapse_entity_kind, remap_collapsed_entity_sides};
pub use cubemaps::remap_collapsed_cubemap_sides;
pub use declarations::parameter_declaration;
pub use extraction::{equivalent_extraction, verify_extracted_solid};
pub use map_core::instance_parameters::{
    ENTITY_BINDING_FIELDS, REPLACEMENT_KEYS, STATIC_PROP_FIELDS, entity_parameter,
    static_prop_parameter,
};
pub use names::validate_fixup_name;
pub use occurrences::{MAX_OCCURRENCE_BYTES, OccurrencePath, OccurrenceStep, serialize_occurrence};
pub use ordering::{
    ExtractionOrder, collapse_root_order, extraction_order, remap_collapsed_ordering,
};
pub use runtime::runtime_class;

pub const MAX_INSTANCES: usize = map_core::instance_order::MAX_SLOTS;
pub use map_core::instance_order::MAX_EXPANSION_DEPTH;
pub const MAX_FILES: usize = 32;
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_OBJECTS: usize = map_core::instance_order::MAX_IDS;
pub const MAX_SIDES: usize = 65_536;
pub const MAX_BRUSH_SIDES: usize = 128;
pub const MAX_FILE_NODES: usize = 131_072;
pub const MAX_TOTAL_NODES: usize = 1_048_576;
pub const MAX_DEPTH: usize = 32;
pub const MAX_FIELD_BYTES: usize = 512;
pub const MAX_GEOMETRY_WORK: usize = 64_000_000;
const MAX_WASTED_WORK: usize = MAX_GEOMETRY_WORK / 4;
const MAX_SURVEY_WORK: usize = MAX_GEOMETRY_WORK * 4;
pub const MAX_PARENT_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_TERRAIN_SOURCE_VERTICES: usize = 65_536;
pub const MAX_TERRAIN_EXPANDED_VERTICES: usize = 262_144;
pub const MAX_TERRAIN_GRID_WORK: usize = 2_097_152;
pub const MAX_LIGHTING_ORIGIN_NAME_BYTES: usize = 127;
pub const MAX_PREVIEW_MATERIAL_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PREVIEW_MATERIAL_METADATA: usize = 4 * 1024 * 1024;
pub const MAX_PREVIEW_MATERIAL_PATHS: usize = 512;
pub const MAX_PREVIEW_MATERIAL_LOOKUPS: usize = 4096;

#[derive(Clone, Debug)]
pub struct SourceLocation {
    definitions: Arc<Catalog>,
    requested: PathBuf,
    alias: FileStamp,
    directory_alias: Option<FileStamp>,
    directory_identity: Option<FileStamp>,
    root: FileStamp,
    directory: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ReferencePath {
    source: SourceLocation,
    relative: String,
    path: PathBuf,
    bytes: u64,
    identity: FileStamp,
}

#[derive(Clone, Debug)]
pub struct NewReferencePath {
    source: SourceLocation,
    relative: String,
    path: PathBuf,
    directories: Vec<FileStamp>,
}

impl NewReferencePath {
    pub fn relative(&self) -> &str {
        &self.relative
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn verify_metadata(&self) -> io::Result<()> {
        self.source.verify_metadata()?;
        for directory in &self.directories {
            directory.verify_container_identity()?;
        }
        if walk_reference_path(&self.source.directory, &self.relative, true)?.0 != self.path {
            return Err(io::Error::other(
                "New instance reference resolution changed",
            ));
        }
        self.source.verify_metadata()
    }
}

impl ReferencePath {
    pub fn relative(&self) -> &str {
        &self.relative
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn verify_metadata(&self) -> io::Result<()> {
        self.source.verify_metadata()?;
        if resolve_path_in(&self.source.directory, &self.relative)? != self.path {
            return Err(io::Error::other("Instance reference resolution changed"));
        }
        self.identity.verify_metadata()?;
        self.source.verify_metadata()
    }
}

impl SourceLocation {
    pub fn capture(path: &Path) -> io::Result<Self> {
        Self::capture_with_definitions(path, Arc::default())
    }

    pub fn capture_with_definitions(path: &Path, definitions: Arc<Catalog>) -> io::Result<Self> {
        let requested = std::path::absolute(path)?;
        let alias = FileStamp::capture_container(&requested)?;
        let parent = requested
            .parent()
            .ok_or_else(|| io::Error::other("Instance source has no parent directory"))?;
        let directory_alias = parent
            .file_name()
            .map(|_| FileStamp::capture_container(parent))
            .transpose()?;
        let directory = parent.canonicalize()?;
        let directory_identity = directory
            .file_name()
            .map(|_| FileStamp::capture_container(&directory))
            .transpose()?;
        let physical = requested.canonicalize()?;
        if std::fs::metadata(&physical)?.len() > MAX_PARENT_BYTES {
            return Err(io::Error::other("Saved instance parent exceeds 128 MiB"));
        }
        let location = Self {
            definitions,
            requested,
            alias,
            directory_alias,
            directory_identity,
            root: FileStamp::capture(&physical)?,
            directory,
        };
        location.verify_metadata()?;
        Ok(location)
    }

    pub fn reference(&self, value: &str) -> io::Result<ReferencePath> {
        self.verify_metadata()?;
        let relative = filename(value).map_err(io::Error::other)?;
        let path = resolve_path_in(&self.directory, &relative)?;
        let identity = FileStamp::capture(&path)?;
        let metadata = std::fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES as u64 {
            return Err(io::Error::other(
                "Instance reference must be a regular file of at most 4 MiB",
            ));
        }
        if identity.same_file(&self.root) {
            return Err(io::Error::other(
                "Instance reference forms a self-reference cycle",
            ));
        }
        let reference = ReferencePath {
            source: self.clone(),
            relative,
            path,
            bytes: metadata.len(),
            identity,
        };
        reference.verify_metadata()?;
        Ok(reference)
    }

    pub fn new_reference(&self, value: &str) -> io::Result<NewReferencePath> {
        self.verify_metadata()?;
        let relative = filename(value).map_err(io::Error::other)?;
        let (path, directories) = walk_reference_path(&self.directory, &relative, true)?;
        let reference = NewReferencePath {
            source: self.clone(),
            relative,
            path,
            directories,
        };
        reference.verify_metadata()?;
        Ok(reference)
    }

    pub fn reference_from_path(&self, selected: &Path) -> io::Result<ReferencePath> {
        if !selected.is_absolute() {
            return Err(io::Error::other("Choose an absolute instance filename"));
        }
        self.verify_metadata()?;
        let requested_parent = self
            .requested
            .parent()
            .ok_or_else(|| io::Error::other("Instance source has no parent directory"))?;
        let relative = selected
            .strip_prefix(requested_parent)
            .or_else(|_| selected.strip_prefix(&self.directory))
            .map_err(|_| {
                io::Error::other("Choose an instance beneath the referring map directory")
            })?;
        let value = relative
            .to_str()
            .ok_or_else(|| io::Error::other("Instance filename must be valid UTF-8"))?;
        let normalized = filename(value).map_err(io::Error::other)?;
        if Path::new(&normalized) != relative {
            return Err(io::Error::other("Selected instance filename is ambiguous"));
        }
        self.reference(&normalized)
    }

    pub fn verify_metadata(&self) -> io::Result<()> {
        self.alias.verify_metadata()?;
        if let Some(alias) = &self.directory_alias {
            alias.verify_container_identity()?;
        }
        if let Some(directory) = &self.directory_identity {
            directory.verify_container_identity()?;
        }
        if self.requested.canonicalize()? != self.root.path()
            || self
                .requested
                .parent()
                .map(Path::canonicalize)
                .transpose()?
                .as_deref()
                != Some(self.directory.as_path())
        {
            return Err(io::Error::other(
                "Instance referring filename or directory changed",
            ));
        }
        self.root.verify_metadata()
    }

    pub fn hydrate(self, control: &Control) -> io::Result<SourceContext> {
        self.verify_metadata()?;
        let root = FileIdentity::capture_bounded(self.root.path(), MAX_PARENT_BYTES, control)?;
        self.root.verify_identity(&root)?;
        self.verify_metadata()?;
        Ok(SourceContext {
            definitions: self.definitions,
            requested: self.requested,
            alias: self.alias,
            directory_alias: self.directory_alias,
            directory_identity: self.directory_identity,
            root,
            directory: self.directory,
        })
    }
}

#[derive(Clone, Debug)]
pub struct SourceContext {
    definitions: Arc<Catalog>,
    requested: PathBuf,
    alias: FileStamp,
    directory_alias: Option<FileStamp>,
    directory_identity: Option<FileStamp>,
    root: FileIdentity,
    directory: PathBuf,
}

impl SourceContext {
    pub fn capture(path: &Path, control: &Control) -> io::Result<Self> {
        SourceLocation::capture(path)?.hydrate(control)
    }

    pub fn definitions(&self) -> &Catalog {
        &self.definitions
    }

    pub fn path(&self) -> &Path {
        &self.requested
    }
    pub fn root_identity(&self) -> &FileIdentity {
        &self.root
    }
    pub fn verify_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        self.root.verify_bytes(bytes)?;
        self.verify_metadata()
    }
    pub fn verify(&self, control: &Control) -> io::Result<()> {
        self.verify_metadata()?;
        self.root.verify(control)?;
        self.verify_metadata()
    }
    pub fn verify_metadata(&self) -> io::Result<()> {
        self.alias.verify_metadata()?;
        if let Some(alias) = &self.directory_alias {
            alias.verify_container_identity()?;
        }
        if let Some(directory) = &self.directory_identity {
            directory.verify_container_identity()?;
        }
        if self.requested.canonicalize()? != self.root.path()
            || self
                .requested
                .parent()
                .ok_or_else(|| io::Error::other("Instance source has no parent directory"))?
                .canonicalize()?
                != self.directory
        {
            return Err(io::Error::other(
                "Instance referring filename or directory changed",
            ));
        }
        self.root.verify_metadata()
    }
}

#[derive(Clone, Debug)]
pub struct DependencyGuard {
    source: SourceContext,
    files: Vec<(String, FileIdentity)>,
    /// They are watched too, because they can become usable.
    refused_files: Vec<(String, FileIdentity)>,
    /// The paths that lead to no file, and why.
    missing_files: Vec<(String, String)>,
    /// What cannot be a child while it stays as it is, such as a folder.
    unusable_files: Vec<(String, FileStamp)>,
    has_unread_files: bool,
    materials: Option<std::sync::Arc<crate::asset_sources::AssetSourceGuard>>,
}

impl DependencyGuard {
    /// Tells whether two guards read the same. The same relative paths can lead
    /// to other files after the map was moved.
    pub fn contents(&self) -> String {
        self.read_files()
            .map(|(_, file)| {
                let contents = file.sha256().unwrap_or("unreadable");
                format!("{contents} {}\n", file.path().display())
            })
            .collect()
    }

    fn read_files(&self) -> impl Iterator<Item = &(String, FileIdentity)> {
        self.files.iter().chain(&self.refused_files)
    }

    /// Whether nothing can be read in another way without a change that
    /// `verify_metadata` notices. A file can be locked for a moment.
    pub fn is_complete(&self) -> bool {
        !self.has_unread_files
    }

    /// Windows does not tell when a file was repaired without another size or
    /// time.
    pub fn verify_refused_contents(&self, control: &Control) -> io::Result<()> {
        if cfg!(unix) {
            return Ok(());
        }
        self.refused_files
            .iter()
            .try_for_each(|(_, identity)| identity.verify(control))
    }

    pub fn tracks_materials(&self) -> bool {
        self.materials.is_some()
    }

    pub fn child_source(&self, file: &str) -> Result<&FileIdentity, String> {
        let (_, selected) = self
            .files
            .iter()
            .find(|(path, _)| path == file)
            .ok_or("Choose an exact child path from the refreshed instance contents")?;
        let stamp = |source: &FileIdentity| {
            FileStamp::capture(source.path()).map_err(|error| error.to_string())
        };
        let target = stamp(selected)?;
        if target.same_file(&stamp(&self.source.root)?) {
            return Err("The selected child aliases its parent".into());
        }
        for (path, other) in &self.files {
            if path != file && target.same_file(&stamp(other)?) {
                return Err(
                    "Multiple instance paths refer to this child. Use one path before editing it"
                        .into(),
                );
            }
        }
        Ok(selected)
    }

    pub fn preview_child<'a>(
        &self,
        vmf: &'a Vmf,
        file: &str,
        text: &str,
        materials: PreviewMaterials<'_>,
        control: &Control,
        report: &mut Report,
    ) -> Result<PreparedInstances<'a>, String> {
        self.child_source(file)?;
        self.verify(control).map_err(|error| error.to_string())?;
        let prepared = resolve_purpose(
            vmf,
            Some(&self.source),
            control,
            report,
            PreparationPurpose::Preview(materials, Some((file, text))),
        )
        .map_err(|error| error.message)?;
        prepared
            .dependencies()
            .ok_or("Parent has no visible references")?
            .child_source(file)?;
        self.verify_metadata().map_err(|error| error.to_string())?;
        Ok(prepared)
    }

    fn required_path(&self, relative: &str) -> io::Result<PathBuf> {
        resolve_path(&self.source, relative)
            .map_err(|error| io::Error::new(error.kind(), format!("Instance {relative}: {error}")))
    }

    pub fn verify_metadata(&self) -> io::Result<()> {
        self.source.verify_metadata()?;
        let changed = |relative: &str| {
            io::Error::other(format!(
                "Instance dependency resolution changed: {relative}"
            ))
        };
        for (relative, identity) in self.read_files() {
            if self.required_path(relative)? != identity.path() {
                return Err(changed(relative));
            }
            identity.verify_metadata()?;
        }
        for (relative, reason) in &self.missing_files {
            let found = resolve_path(&self.source, relative);
            if found.err().is_none_or(|error| error.to_string() != *reason) {
                return Err(changed(relative));
            }
        }
        for (relative, file) in &self.unusable_files {
            file.verify_path(&self.required_path(relative)?)?;
        }
        if let Some(materials) = &self.materials {
            materials.verify_metadata()?;
        }
        Ok(())
    }

    /// Not every system tells by the metadata that a file has other content.
    pub fn verify_contents(&self, control: &Control) -> io::Result<()> {
        self.verify_metadata()?;
        for (_, identity) in self.read_files() {
            identity.verify(control)?;
        }
        Ok(())
    }

    pub fn verify(&self, control: &Control) -> io::Result<()> {
        self.verify_contents(control)?;
        self.source.verify(control)?;
        self.verify_metadata()
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DependencyInfo {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct InstanceStats {
    pub instances: usize,
    pub max_expansion_depth: usize,
    pub files: usize,
    pub world_brushes: usize,
    pub detail_brushes: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub brush_models: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub areaportals: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub consumed_origin_brushes: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub terrain_patches: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub terrain_vertices: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub point_lights: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub spot_lights: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub environment_lights: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub fog_controllers: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub sprites: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub static_props: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub runtime_props: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub runtime_entities: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub region_excluded: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub lighting_origins: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub spotlight_targets: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub player_spawns: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub visclusters: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub occluders: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub overlays: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub cubemaps: usize,
    pub dependencies: Vec<DependencyInfo>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_instance(entity: &Entity) -> bool {
    entity
        .classname()
        .is_some_and(|class| class.eq_ignore_ascii_case("func_instance"))
}

/// Whether the map has too much in it, whatever its instances contain.
pub fn exceeds_limits(vmf: &Vmf) -> bool {
    let helpers = vmf
        .entities
        .iter()
        .filter(|entity| !entity.hidden && is_instance(entity));
    helpers.take(MAX_INSTANCES + 1).count() > MAX_INSTANCES || has_too_many_ids(vmf)
}

fn has_too_many_ids(vmf: &Vmf) -> bool {
    vmf.object_ids().take(MAX_OBJECTS + 1).count() > MAX_OBJECTS
        || vmf.side_ids().take(MAX_SIDES + 1).count() > MAX_SIDES
}

pub fn requires_source(vmf: &Vmf) -> bool {
    vmf.entities
        .iter()
        .any(|entity| !entity.hidden && is_instance(entity))
}

fn field(value: &str) -> Result<(), String> {
    if value.len() > MAX_FIELD_BYTES || value.contains('\0') {
        return Err(format!(
            "Instance field exceeds {MAX_FIELD_BYTES} bytes or contains NUL"
        ));
    }
    Ok(())
}

fn vector(entity: &Entity, key: &str) -> Result<DVec3, String> {
    let Some(value) = entity.properties.get(key) else {
        return Ok(DVec3::ZERO);
    };
    field(value)?;
    parse_vec3(value)
        .filter(|point| point.is_finite() && point.as_vec3().is_finite())
        .ok_or_else(|| format!("Instance {key} requires three finite coordinates"))
}

pub fn filename(value: &str) -> Result<String, String> {
    field(value)?;
    let relative = value.replace('\\', "/");
    if relative.is_empty()
        || relative.contains(':')
        || relative.bytes().any(|byte| byte.is_ascii_control())
        || !Path::new(&relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        || !Path::new(&relative)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vmf"))
    {
        return Err("Instance file must be a relative .vmf path without traversal, absolute roots or drive prefixes".into());
    }
    Ok(Path::new(&relative)
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned())
}

fn resolve_path(source: &SourceContext, relative: &str) -> io::Result<PathBuf> {
    resolve_path_in(&source.directory, relative)
}

fn resolve_path_in(directory: &Path, relative: &str) -> io::Result<PathBuf> {
    walk_reference_path(directory, relative, false).map(|(path, _)| path)
}

fn walk_reference_path(
    directory: &Path,
    relative: &str,
    absent_leaf: bool,
) -> io::Result<(PathBuf, Vec<FileStamp>)> {
    let relative = filename(relative).map_err(io::Error::other)?;
    let mut path = directory.to_owned();
    let mut directories = Vec::new();
    let mut components = Path::new(&relative).components().peekable();
    while let Some(part) = components.next() {
        path.push(part);
        if absent_leaf && components.peek().is_none() {
            return match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((path, directories)),
                Err(error) => Err(error),
                Ok(_) => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "New instance reference destination already exists",
                )),
            };
        }
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() {
            return Err(io::Error::other(
                "Instance dependency paths cannot contain symlinks",
            ));
        }
        if absent_leaf {
            if !metadata.is_dir() {
                return Err(io::Error::other(
                    "New instance reference parents must be existing directories",
                ));
            }
            directories.push(FileStamp::capture_container(&path)?);
        }
    }
    Ok((path, directories))
}

pub fn helper_admission(entity: &Entity) -> Result<(), String> {
    admit_helper(entity, false).map_err(|error| error.to_string())
}

pub fn helper_template_admission(entity: &Entity) -> Result<(), String> {
    admit_helper(entity, true).map_err(|error| error.to_string())
}

fn admit_helper(entity: &Entity, template: bool) -> Result<(), NameError> {
    if !is_instance(entity) {
        return Err("Choose a func_instance reference to expand".into());
    }
    if !entity.solids.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
        || !entity.extra.is_empty()
    {
        return Err("Brush instances cannot have brushes, connections or opaque blocks".into());
    }
    let mut keys = BTreeSet::new();
    for (key, value) in entity.properties.iter() {
        field(key)?;
        let lower = key.to_ascii_lowercase();
        field(value).map_err(|error| {
            if matches!(lower.as_str(), "targetname" | "fixup_style") {
                NameError::unusable(error)
            } else {
                error.into()
            }
        })?;
        if !keys.insert(lower.clone()) {
            return Err(format!("Instance repeats property {key}").into());
        }
        if lower.starts_with("replace") {
            bindings::replacement(key, value, template)
                .map_err(|error| format!("Instance {key}: {error}"))?;
        } else if matches!(
            lower.as_str(),
            "targetname" | "fixup_style" | "origin" | "angles" | "name" | "file"
        ) && value.contains('$')
        {
            if entity_parameter(entity.classname().unwrap_or_default(), key, value).is_none() {
                return Err(NameError::unusable(format!(
                    "Instance {key} requires $identifier tokens and a canonical field name"
                )));
            }
            if template && matches!(lower.as_str(), "origin" | "angles") {
                bindings::validate_vector_template(key, value)?;
            }
            if !template {
                return Err(NameError::unusable(format!(
                    "Instance {key} needs an immediate parent binding for {value}"
                )));
            }
        } else if !matches!(
            lower.as_str(),
            "classname" | "origin" | "angles" | "file" | "fixup_style" | "targetname" | "name"
        ) {
            return Err(format!("Unsupported instance property {key}").into());
        }
    }
    if template {
        bindings::Bindings::validate_template(entity)?;
    } else {
        bindings::Bindings::new(entity)?;
    }
    let bound = |key: &str| template && entity.properties.get(key).is_some_and(|v| v.contains('$'));
    if !bound("file") {
        filename(
            entity
                .properties
                .get("file")
                .ok_or("Instance file is missing")?,
        )?;
    }
    if !bound("origin")
        && vector(entity, "origin")?.abs().max_element() > crate::map::MAX_COMPILE_COORD
    {
        return Err("Instance origin exceeds Source compile bounds".into());
    }
    if !bound("angles") {
        vector(entity, "angles")?;
    }
    if !bound("fixup_style") {
        names::fixup(entity).map_err(NameError::unusable)?;
    }
    Ok(())
}

pub(crate) fn checked_solid_geometry_controlled(
    solid: &Solid,
    control: &Control,
) -> Result<BrushGeometry, String> {
    checked_placement_geometry(solid, control, false)
}

fn checked_placement_geometry(
    solid: &Solid,
    control: &Control,
    world: bool,
) -> Result<BrushGeometry, String> {
    map_core::liquid::validate_brush_metadata(solid, world)?;
    let precise = solid
        .sides
        .iter()
        .map(|side| side.precise_vertices())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    if solid.sides.len() > MAX_BRUSH_SIDES
        || precise.iter().flatten().any(|ring| ring.has_opaque_fields)
    {
        return Err(format!(
            "Child brush {} exceeds {MAX_BRUSH_SIDES} sides or has opaque metadata",
            solid.id
        ));
    }
    for side in &solid.sides {
        field(&side.material)?;
        if !side.rotation.is_finite() || side.lightmap_scale == 0 {
            return Err(format!(
                "Child side {} has invalid rotation or lightmap scale",
                side.id
            ));
        }
        if side
            .extra
            .iter()
            .any(|node| !source_formats::vmf::is_precise_vertices_key(&node.key))
            || !side.extra_properties.0.is_empty()
        {
            return Err(format!("Child side {} has opaque metadata", side.id));
        }
        for axis in [&side.u_axis, &side.v_axis] {
            if !axis.axis.is_finite()
                || axis.axis.length_squared() <= 0.0
                || !axis.scale.is_finite()
                || axis.scale == 0.0
                || !axis.offset.is_finite()
                || !(axis.axis / axis.scale).as_vec3().is_finite()
                || !(axis.offset as f32).is_finite()
            {
                return Err(format!(
                    "Child side {} has invalid texture coordinates",
                    side.id
                ));
            }
        }
    }
    let geometry = BrushGeometry::from_solid(solid)
        .map_err(|error| format!("Child brush {}: {error}", solid.id))?;
    if !geometry.mins.is_finite()
        || !geometry.maxs.is_finite()
        || !geometry.mins.cmplt(geometry.maxs).all()
        || geometry.mins.abs().max(geometry.maxs.abs()).max_element()
            > crate::map::MAX_COMPILE_COORD
    {
        return Err(format!(
            "Child brush {} exceeds finite Source compile bounds",
            solid.id
        ));
    }
    terrain::check_solid(solid, &geometry, control)?;
    Ok(geometry)
}

fn child_metadata(child: &Vmf) -> Result<(), String> {
    child.validate_ids().map_err(|error| error.to_string())?;
    editor_metadata::admit(child)?;
    for key in ["vscripts", "thinkfunction"] {
        if child
            .world
            .properties
            .get_all(key)
            .any(|value| !value.is_empty())
        {
            return Err(format!(
                "Set world {key} on the parent map. An instance cannot replace the root world script."
            ));
        }
    }
    if !child.world.extra.is_empty() || !child.visgroups_extra.is_empty() {
        return Err("Instance child has unknown or compiler-owned map metadata".into());
    }
    Ok(())
}

fn child_admission(
    child: &Vmf,
    control: &Control,
    targets: &map_core::light::Targets<'_>,
    definitions: &source_formats::fgd::Catalog,
) -> Result<(), String> {
    let mut light_groups = crate::lighting::styles::Groups::default();
    for entity in child.entities.iter().filter(|entity| !entity.hidden) {
        control.checkpoint()?;
        if is_instance(entity) {
            continue;
        }
        if let Some(kind) = entities::kind(entity) {
            entities::admit_with_targets(entity, kind, targets, definitions, &mut light_groups)
                .map_err(|error| format!("Child {} {}: {error}", kind.label(), entity.id))?;
            continue;
        }
        if brush_models::is_model(entity) {
            brush_models::admit(entity)
                .map_err(|error| format!("Child brush model {}: {error}", entity.id))?;
            continue;
        }
        if visclusters::is_helper(entity) {
            visclusters::admit(entity)
                .map_err(|error| format!("Child viscluster {}: {error}", entity.id))?;
            continue;
        }
        if occluders::is_helper(entity) {
            occluders::admit(entity)
                .map_err(|error| format!("Child occluder {}: {error}", entity.id))?;
            continue;
        }
        if overlays::is_helper(entity) {
            overlays::admit(entity)
                .map_err(|error| format!("Child overlay {}: {error}", entity.id))?;
            continue;
        }
        if cubemaps::is_helper(entity) {
            cubemaps::admit(entity)
                .map_err(|error| format!("Child cubemap {}: {error}", entity.id))?;
            continue;
        }
        for (key, value) in entity.properties.iter() {
            field(key)?;
            field(value)?;
        }
        if !map_core::brush::is_detail(entity) {
            return Err(format!(
                "Child entity {} ({}) is not a supported instance point, brush model or compiler helper",
                entity.id,
                entity.classname().unwrap_or("missing class")
            ));
        }
        if !entity.extra.is_empty()
            || entity
                .connections
                .as_ref()
                .is_some_and(|pairs| !pairs.is_empty())
        {
            return Err("Child detail entity has opaque blocks or connections".into());
        }
        let mut seen = BTreeSet::new();
        for (key, value) in entity.properties.iter() {
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(format!("Child detail repeats {key}"));
            }
            match key.to_ascii_lowercase().as_str() {
                "classname" => {}
                "origin"
                    if vector(entity, key)?.abs().max_element()
                        <= crate::map::MAX_COMPILE_COORD => {}
                "angles" if vector(entity, key)? == DVec3::ZERO => {}
                "mindxlevel" | "maxdxlevel" if value.trim().parse::<u32>().ok() == Some(0) => {}
                _ => return Err(format!("Child detail property {key} is unsupported")),
            }
        }
    }
    Ok(())
}

type LegacyOrigin = (u32, String, u32, Option<u32>);

#[derive(Debug)]
struct SourceOrigin {
    legacy: LegacyOrigin,
    occurrence: std::sync::Arc<OccurrencePath>,
}

type Provenance = BTreeMap<String, SourceOrigin>;

#[derive(Clone, Copy, Debug)]
pub struct StaticPropPose {
    pub origin: DVec3,
    pub angles: DVec3,
}

impl StaticPropPose {
    pub fn validate_all(
        poses: &[Self],
        header: source_formats::mdl::ModelHeader,
        control: &Control,
    ) -> Result<(), String> {
        for (index, pose) in poses.iter().enumerate() {
            control.checkpoint()?;
            pose.validate_model_bounds(header).map_err(|error| {
                if index == 0 {
                    format!("source pose: {error}")
                } else {
                    format!("intermediate pose {index}: {error}")
                }
            })?;
        }
        Ok(())
    }

    pub fn validate_model_bounds(
        self,
        header: source_formats::mdl::ModelHeader,
    ) -> Result<(), String> {
        let rotation = map_core::query::source_angle_rotation(self.angles);
        crate::static_props::validate_bounds(header, self.origin, rotation)
    }
}

pub(crate) type StaticPropPoses = BTreeMap<u32, Vec<StaticPropPose>>;

pub(crate) type StaticPropBindings = BTreeMap<u32, crate::lighting_origins::Binding>;

#[derive(Default)]
pub(crate) struct StaticPropMetadata<'a> {
    pub poses: Option<&'a StaticPropPoses>,
    pub lighting_origins: Option<&'a StaticPropBindings>,
}

pub const BRUSH_MODEL_PREPARATION_DEFERRED: &str = "Source-only resolution defers child brush-model pivots, initial poses and local bounds. Load contents or compile with mounted materials to resolve them.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushModelPreparation {
    Absent,
    Deferred,
    Resolved,
}

#[derive(Clone, Copy)]
pub struct PreviewMaterials<'a> {
    pub game: &'a GameFs,
    pub brush_texture_shadows: bool,
}

#[derive(Clone, Copy)]
enum PreparationPurpose<'a> {
    Reference,
    /// Perhaps with another text for one file.
    Entities(Option<(&'a str, &'a str)>),
    Preview(PreviewMaterials<'a>, Option<(&'a str, &'a str)>),
    Checks(PreviewMaterials<'a>),
    Collapse(Option<(&'a GameFs, bool)>),
    Compile(&'a GameFs, bool, Option<&'a Catalog>),
}

impl<'a> PreparationPurpose<'a> {
    fn is_collapse(self) -> bool {
        matches!(self, Self::Collapse(_))
    }

    fn materials(self) -> Option<(&'a GameFs, bool)> {
        match self {
            Self::Compile(fs, shadows, _) => Some((fs, shadows)),
            Self::Collapse(materials) => materials,
            Self::Preview(materials, _) | Self::Checks(materials) => {
                Some((materials.game, materials.brush_texture_shadows))
            }
            Self::Reference | Self::Entities(_) => None,
        }
    }

    fn changed_file(self) -> Option<(&'a str, &'a str)> {
        match self {
            Self::Preview(_, changed) | Self::Entities(changed) => changed,
            Self::Reference | Self::Checks(_) | Self::Collapse(_) | Self::Compile(..) => None,
        }
    }

    fn tracks_materials(self) -> bool {
        matches!(self, Self::Preview(..) | Self::Checks(_))
    }

    fn material_sources(self) -> crate::asset_sources::BuildMaterialSources {
        if !self.tracks_materials() {
            return crate::asset_sources::BuildMaterialSources::default();
        }
        crate::asset_sources::BuildMaterialSources::bounded_with_trace(
            MAX_PREVIEW_MATERIAL_BYTES,
            MAX_PREVIEW_MATERIAL_PATHS,
            MAX_PREVIEW_MATERIAL_PATHS,
            MAX_PREVIEW_MATERIAL_LOOKUPS,
            Some(source_formats::gamefs::SourceTraceLimits {
                rows: MAX_PREVIEW_MATERIAL_LOOKUPS,
                bytes: MAX_PREVIEW_MATERIAL_METADATA,
                path_bytes: 4096,
            }),
        )
    }
}

pub struct PreparedInstances<'a> {
    pub(crate) vmf: Cow<'a, Vmf>,
    pub(crate) dependencies: Option<DependencyGuard>,
    pub(crate) stats: Option<InstanceStats>,
    pub(crate) static_prop_poses: StaticPropPoses,
    static_prop_bindings: StaticPropBindings,
    provenance: Provenance,
    occurrence_budget: occurrences::OccurrenceBudget,
    pub(crate) material_sources: Option<crate::asset_sources::BuildMaterialSources>,
    collapse_order: Option<map_core::instance_order::Ordering>,
    unusable: names::Unusable,
}

pub(crate) type Prepared<'a> = PreparedInstances<'a>;

pub struct InstanceBrush<'a> {
    pub owner: u32,
    pub file: &'a str,
    pub original: u32,
    pub detail: bool,
    pub model: Option<&'a Entity>,
    pub visibility_helper: Option<(&'static str, &'a Entity)>,
    pub solid: &'a Solid,
}

impl PreparedInstances<'_> {
    pub(crate) fn check_region_parents(
        &self,
        vmf: &Vmf,
        control: &Control,
    ) -> Result<(), Diagnostic> {
        runtime::check_links(vmf, &self.provenance, None, &mut 0, control, None)
    }

    pub fn collapse_ordering(&self) -> Result<&map_core::instance_order::Ordering, String> {
        self.collapse_order
            .as_ref()
            .ok_or_else(|| "Prepared source has no editable collapse ordering plan".into())
    }
    pub(crate) fn static_prop_metadata(&self) -> StaticPropMetadata<'_> {
        StaticPropMetadata {
            poses: Some(&self.static_prop_poses),
            lighting_origins: Some(&self.static_prop_bindings),
        }
    }
    /// Reference geometry and provenance; deferred model pivots are not compile-ready.
    /// Use `compilation_vmf` when resolved model geometry is required.
    pub fn vmf(&self) -> &Vmf {
        self.vmf.as_ref()
    }

    /// Consumes reference source; material-dependent brush-model pivots may remain deferred.
    pub fn into_vmf(self) -> Vmf {
        self.vmf.into_owned()
    }

    pub fn brush_model_preparation(&self) -> BrushModelPreparation {
        if !self.has_brush_models() {
            BrushModelPreparation::Absent
        } else if self.material_sources.is_some()
            || self
                .dependencies
                .as_ref()
                .is_some_and(DependencyGuard::tracks_materials)
        {
            BrushModelPreparation::Resolved
        } else {
            BrushModelPreparation::Deferred
        }
    }

    pub fn compilation_vmf(&self) -> Result<&Vmf, &'static str> {
        if self.brush_model_preparation() == BrushModelPreparation::Deferred {
            return Err(BRUSH_MODEL_PREPARATION_DEFERRED);
        }
        Ok(self.vmf.as_ref())
    }

    /// The instances that [`resolve_entities`] left out, and why.
    pub fn unusable(&self) -> &BTreeMap<u32, Diagnostic> {
        &self.unusable
    }

    pub fn dependencies(&self) -> Option<&DependencyGuard> {
        self.dependencies.as_ref()
    }

    pub fn stats(&self) -> Option<&InstanceStats> {
        self.stats.as_ref()
    }

    pub fn root_entity(&self, generated: u32) -> Option<u32> {
        self.provenance
            .get(&format!("entity:{generated}"))
            .map(|source| source.legacy.0)
    }

    pub fn entity_origin(&self, generated: u32) -> Option<(u32, &str, u32)> {
        let (owner, file, original, _) =
            &self.provenance.get(&format!("entity:{generated}"))?.legacy;
        Some((*owner, file, *original))
    }

    pub fn entity_occurrence(&self, generated: u32) -> Option<&std::sync::Arc<OccurrencePath>> {
        self.provenance
            .get(&format!("entity:{generated}"))
            .map(|source| &source.occurrence)
    }

    pub fn static_prop_poses(&self, generated: u32) -> Option<&[StaticPropPose]> {
        self.static_prop_poses.get(&generated).map(Vec::as_slice)
    }

    pub fn face_occurrence(&self, side: u32) -> Option<&std::sync::Arc<OccurrencePath>> {
        self.provenance
            .get(&format!("side:{side}"))
            .map(|source| &source.occurrence)
    }

    pub fn occurrence_bytes(&self) -> usize {
        self.occurrence_budget.paths_bytes()
    }

    pub(crate) fn has_brush_models(&self) -> bool {
        self.stats
            .as_ref()
            .is_some_and(|stats| stats.brush_models > 0 || stats.areaportals > 0)
    }

    pub(crate) fn validate_brush_model_materials(
        &self,
        fs: &source_formats::gamefs::GameFs,
        sources: &crate::asset_sources::BuildMaterialSources,
        control: &Control,
        brush_texture_shadows: bool,
    ) -> Result<(), Diagnostic> {
        let entities = self.vmf.entities.iter().filter(|entity| {
            brush_models::is_model(entity) && self.root_entity(entity.id).is_some()
        });
        brush_models::validate_materials(entities, fs, sources, control, brush_texture_shadows)
    }

    pub fn generated_brushes(&self) -> impl Iterator<Item = InstanceBrush<'_>> {
        self.brushes(false)
    }

    pub fn reference_brushes(
        &self,
    ) -> Result<impl Iterator<Item = InstanceBrush<'_>>, &'static str> {
        self.compilation_vmf()?;
        if self.collapse_order.is_some() {
            return Err("Editable collapse geometry may still contain origin volumes");
        }
        Ok(self.brushes(true))
    }

    fn brushes(&self, reference: bool) -> impl Iterator<Item = InstanceBrush<'_>> {
        self.vmf
            .world
            .solids
            .iter()
            .map(|solid| (solid, false, None, None))
            .chain(
                self.vmf
                    .entities
                    .iter()
                    .filter_map(move |entity| {
                        let helper = if visclusters::is_helper(entity) {
                            Some("func_viscluster")
                        } else if occluders::is_helper(entity) {
                            Some("func_occluder")
                        } else {
                            brush_models::portal_class(entity)
                        };
                        if let Some(class) = helper {
                            return reference.then_some((entity, None, Some((class, entity))));
                        }
                        let model = if brush_models::is_model(entity) {
                            if !reference || crate::water_analog::declared(entity).is_some() {
                                return None;
                            }
                            Some(entity)
                        } else {
                            None
                        };
                        Some((entity, model, None))
                    })
                    .flat_map(|(entity, model, helper)| {
                        let detail = model.is_none() && helper.is_none();
                        entity
                            .solids
                            .iter()
                            .map(move |solid| (solid, detail, model, helper))
                    }),
            )
            .filter_map(move |(solid, detail, model, visibility_helper)| {
                let (owner, file, original, _) =
                    &self.provenance.get(&format!("solid:{}", solid.id))?.legacy;
                Some(InstanceBrush {
                    owner: *owner,
                    file,
                    original: *original,
                    detail,
                    model,
                    visibility_helper,
                    solid,
                })
            })
    }

    pub fn face_origin(&self, side: u32) -> Option<(u32, &str, u32, u32)> {
        let (owner, file, original, solid) = &self.provenance.get(&format!("side:{side}"))?.legacy;
        Some((*owner, file, (*solid)?, *original))
    }

    pub fn annotate(&self, report: &mut Report) {
        for diagnostic in &mut report.diagnostics {
            if let Some((owner, path, original, _)) = diagnostic
                .object
                .as_ref()
                .and_then(|object| self.provenance.get(object))
                .map(|source| &source.legacy)
            {
                diagnostic.message = format!(
                    "{} (instance {path}, child object {original})",
                    diagnostic.message
                );
                diagnostic.object = Some(format!("entity:{owner}"));
            }
        }
    }
}

/// Like [`resolve`], but without world and detail brushes of the instances.
/// Inserting those takes most of the time. Leaves out instances that cannot be used.
pub fn resolve_entities<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    changed_file: Option<(&str, &str)>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    let purpose = PreparationPurpose::Entities(changed_file);
    resolve_purpose(vmf, source, control, report, purpose)
}

/// Resolve material-free reference data. Brush-model pivot/local checks remain deferred.
pub fn resolve<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_purpose(vmf, source, control, report, PreparationPurpose::Reference)
}

pub fn resolve_for_preview<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    materials: PreviewMaterials<'_>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_purpose(
        vmf,
        source,
        control,
        report,
        PreparationPurpose::Preview(materials, None),
    )
}

pub fn resolve_for_checks<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    materials: PreviewMaterials<'_>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_purpose(
        vmf,
        source,
        control,
        report,
        PreparationPurpose::Checks(materials),
    )
}

pub fn selected_collapse_roots(vmf: &Vmf, selected: &[ObjectId]) -> Result<Vec<ObjectId>, String> {
    if selected.is_empty() || selected.len() > MAX_INSTANCES {
        return Err("Select a nonempty set of visible root instance references within the compiler reference limit".into());
    }
    let mut ids = BTreeSet::new();
    for &id in selected {
        if !matches!(id, ObjectId::Entity(_)) {
            return Err("Select only complete visible root instance references before collapsing selected references".into());
        }
        if !ids.insert(id) {
            return Err("Selected collapse root IDs must be unique".into());
        }
    }
    let ordered = collapse_root_order(vmf)?;
    let admitted = ordered
        .into_iter()
        .filter(|id| ids.contains(id))
        .collect::<Vec<_>>();
    if admitted.len() != ids.len() {
        return Err("Select only complete visible root instance references".into());
    }

    Ok(admitted)
}

pub fn resolve_for_collapse<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_collapse_roots(vmf, source, control, report, None, None)
}

pub fn resolve_for_selected_collapse<'a>(
    vmf: &'a Vmf,
    selected: &[ObjectId],
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    let roots = selected_collapse_roots(vmf, selected)
        .map_err(|message| Diagnostic::error(message, None, None))?
        .into_iter()
        .map(|id| match id {
            ObjectId::Entity(id) => id,
            _ => unreachable!(),
        })
        .collect::<BTreeSet<_>>();
    resolve_collapse_roots(vmf, source, control, report, Some(&roots), None)
}

pub fn resolve_for_collapse_with_materials<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    fs: &source_formats::gamefs::GameFs,
    brush_texture_shadows: bool,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_collapse_roots(
        vmf,
        source,
        control,
        report,
        None,
        Some((fs, brush_texture_shadows)),
    )
}

pub fn resolve_for_selected_collapse_with_materials<'a>(
    vmf: &'a Vmf,
    selected: &[ObjectId],
    source: Option<&SourceContext>,
    fs: &source_formats::gamefs::GameFs,
    brush_texture_shadows: bool,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    let roots = selected_collapse_roots(vmf, selected)
        .map_err(|message| Diagnostic::error(message, None, None))?
        .into_iter()
        .map(|id| match id {
            ObjectId::Entity(id) => id,
            _ => unreachable!(),
        })
        .collect::<BTreeSet<_>>();
    resolve_collapse_roots(
        vmf,
        source,
        control,
        report,
        Some(&roots),
        Some((fs, brush_texture_shadows)),
    )
}

fn resolve_collapse_roots<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
    roots: Option<&BTreeSet<u32>>,
    materials: Option<(&source_formats::gamefs::GameFs, bool)>,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    for helper in vmf.entities.iter().filter(|entity| {
        !entity.hidden
            && is_instance(entity)
            && roots.is_none_or(|roots| roots.contains(&entity.id))
    }) {
        collapse::helper(helper).map_err(|message| {
            Diagnostic::error(
                message,
                Some(format!("entity:{}", helper.id)),
                helper.origin(),
            )
        })?;
    }
    resolve_purpose_roots(
        vmf,
        source,
        control,
        report,
        PreparationPurpose::Collapse(materials),
        roots,
    )
}

/// Resolve material-aware expanded geometry for inspection.
/// Compile the original VMF with `compile_with_source_controlled` to retain publication custody.
pub fn resolve_for_compile<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    fs: &source_formats::gamefs::GameFs,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_for_compile_with_texture_shadows(vmf, source, fs, false, control, report)
}

pub fn resolve_for_compile_with_texture_shadows<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    fs: &source_formats::gamefs::GameFs,
    brush_texture_shadows: bool,
    control: &Control,
    report: &mut Report,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_purpose(
        vmf,
        source,
        control,
        report,
        PreparationPurpose::Compile(
            fs,
            brush_texture_shadows,
            source.map(SourceContext::definitions),
        ),
    )
}

fn resolve_purpose<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
    purpose: PreparationPurpose<'_>,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    resolve_purpose_roots(vmf, source, control, report, purpose, None)
}

fn resolve_purpose_roots<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
    purpose: PreparationPurpose<'_>,
    roots: Option<&BTreeSet<u32>>,
) -> Result<PreparedInstances<'a>, Diagnostic> {
    if requires_source(vmf) && source.is_none() {
        return Err(Diagnostic::error(
            "Save the parent VMF before resolving instances",
            None,
            None,
        ));
    }
    prepare_purpose_roots(vmf, source, control, report, purpose, roots)
}

pub(crate) fn prepare_for_compile<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    definitions: Option<&Catalog>,
    fs: &source_formats::gamefs::GameFs,
    brush_texture_shadows: bool,
    control: &Control,
    report: &mut Report,
) -> Result<Prepared<'a>, Diagnostic> {
    prepare_purpose(
        vmf,
        source,
        control,
        report,
        PreparationPurpose::Compile(
            fs,
            brush_texture_shadows,
            source.map(SourceContext::definitions).or(definitions),
        ),
    )
}

fn prepare_purpose<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
    purpose: PreparationPurpose<'_>,
) -> Result<Prepared<'a>, Diagnostic> {
    prepare_purpose_roots(vmf, source, control, report, purpose, None)
}

fn consume_helpers(
    mut document: Document,
    helpers: &[&Entity],
    declaration: Option<u32>,
) -> Result<Vmf, String> {
    document
        .edit("consume instance helpers", |tx| {
            for id in helpers.iter().map(|helper| helper.id).chain(declaration) {
                tx.remove(ObjectId::Entity(id))?;
            }
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    Ok(document.into_vmf())
}

fn refusal(root: &Entity, error: NameError) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(
        error.to_string(),
        Some(format!("entity:{}", root.id)),
        root.origin().filter(|point| point.is_finite()),
    );
    diagnostic.code = error.code();
    diagnostic
}

fn prepare_purpose_roots<'a>(
    vmf: &'a Vmf,
    source: Option<&SourceContext>,
    control: &Control,
    report: &mut Report,
    purpose: PreparationPurpose<'_>,
    roots: Option<&BTreeSet<u32>>,
) -> Result<Prepared<'a>, Diagnostic> {
    let mut prepared = Prepared {
        vmf: Cow::Borrowed(vmf),
        dependencies: None,
        stats: None,
        static_prop_poses: BTreeMap::new(),
        static_prop_bindings: BTreeMap::new(),
        provenance: BTreeMap::new(),
        occurrence_budget: occurrences::OccurrenceBudget::default(),
        material_sources: None,
        collapse_order: None,
        unusable: names::Unusable::new(),
    };
    validate_precise(vmf, control).map_err(|message| Diagnostic::error(message, None, None))?;
    let mut order_work = 0;
    if let PreparationPurpose::Compile(_, _, definitions) = purpose {
        outputs::normalize(&mut prepared.vmf, definitions, &mut order_work, control)
            .map_err(|message| Diagnostic::error(message, None, None))?;
    }
    let vmf = prepared.vmf.as_ref();
    let declaration = parameter_declaration(vmf)?.filter(|_| !purpose.is_collapse());
    if matches!(purpose, PreparationPurpose::Compile(..)) {
        for solid in bindings::visible_solids(vmf) {
            control
                .checkpoint()
                .map_err(|message| Diagnostic::error(message, None, None))?;
            for side in &solid.sides {
                if let Some(message) = unresolved_material(solid.id, side) {
                    return Err(Diagnostic::error(
                        message,
                        Some(format!("solid:{}", solid.id)),
                        None,
                    ));
                }
            }
        }
        for entity in vmf.entities.iter().filter(|entity| !entity.hidden) {
            if let Some((_, message)) = unresolved_parameter(entity) {
                return Err(Diagnostic::error(
                    message,
                    Some(format!("entity:{}", entity.id)),
                    entity.origin().filter(|point| point.is_finite()),
                ));
            }
        }
    }
    let order_plan =
        ordering::ScopePlan::capture(vmf, purpose.is_collapse(), &mut order_work, control)
            .map_err(|message| Diagnostic::error(message, None, None))?;
    if !requires_source(vmf) {
        if order_plan.order.is_some() || declaration.is_some() {
            let error = |message| Diagnostic::error(message, None, None);
            let mut output = vmf.clone();
            if declaration.is_some() {
                let document = Document::try_new(output).map_err(|err| error(err.to_string()))?;
                output = consume_helpers(document, &[], declaration).map_err(error)?;
            }
            if order_plan.order.is_some() {
                ordering::apply(
                    &mut output,
                    &order_plan,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    &mut order_work,
                    control,
                )
                .map_err(error)?;
            }
            prepared.vmf = Cow::Owned(output);
        }
        return Ok(prepared);
    }
    let Some(source) = source else {
        return Ok(prepared);
    };
    let helpers = order_plan
        .roots(vmf)
        .map_err(|message| Diagnostic::error(message, None, None))?
        .into_iter()
        .filter(|entity| !entity.hidden && roots.is_none_or(|roots| roots.contains(&entity.id)))
        .take(MAX_INSTANCES + 1)
        .collect::<Vec<_>>();
    let failure = |entity: &Entity, message: String| refusal(entity, message.into());
    let first = helpers[0];
    let check = |result: Result<(), String>| result.map_err(|error| failure(first, error));
    check(vmf.validate_ids().map_err(|error| error.to_string()))?;
    if helpers.len() > MAX_INSTANCES || has_too_many_ids(vmf) {
        return Err(failure(
            first,
            "Instance expansion exceeds object, side or occurrence limits".into(),
        ));
    }
    source
        .verify(control)
        .map_err(|error| failure(first, error.to_string()))?;
    let expansion = expand::Expansion::new(vmf, source, control, report, purpose, order_work);
    let mut expansion = expansion.map_err(|error| Diagnostic::error(error, None, None))?;
    let skips_unusable = matches!(purpose, PreparationPurpose::Entities(_));
    let mut unusable = names::Unusable::new();
    let mut leave_out = |root: &Entity, problem: Diagnostic| {
        if !skips_unusable {
            return Err(problem);
        }
        unusable.insert(root.id, problem);
        Ok(())
    };
    let mut surveyed = Vec::with_capacity(helpers.len());
    for root in helpers {
        match expansion.survey(root) {
            Ok(survey) => surveyed.push((root, survey)),
            Err(error) => leave_out(root, refusal(root, error))?,
        }
    }
    expansion
        .begin_placing(&order_plan)
        .map_err(|error| Diagnostic::error(error, None, None))?;
    let mut document =
        Document::try_new(vmf.clone()).map_err(|error| failure(first, error.to_string()))?;
    let mut placed = Vec::with_capacity(surveyed.len());
    for (root, survey) in surveyed {
        match expansion.place(&mut document, root, survey) {
            Ok(()) => placed.push(root),
            Err(problem) => leave_out(root, problem)?,
        }
    }
    let mut expanded =
        consume_helpers(document, &placed, declaration).map_err(|error| failure(first, error))?;
    check(expanded.validate_ids().map_err(|error| error.to_string()))?;
    prepared.unusable = unusable;
    expansion.check_links(&expanded, skips_unusable.then_some(&mut prepared.unusable))?;
    let mut expanded_sources = expansion.finish();
    ordering::apply(
        &mut expanded,
        &order_plan,
        &expanded_sources.provenance,
        &expanded_sources.ordering,
        &mut expanded_sources.work,
        control,
    )
    .map_err(|error| failure(first, error))?;
    if purpose.is_collapse() {
        prepared.collapse_order = Some(
            ordering::materialized(
                &order_plan,
                &expanded,
                &expanded_sources.provenance,
                &expanded_sources.nested_counts,
                expanded_sources.origin_custody,
                &mut expanded_sources.work,
                control,
            )
            .map_err(|error| failure(first, error))?,
        );
    }
    let stats = expanded_sources.stats;
    prepared.provenance = expanded_sources.provenance;
    prepared.occurrence_budget = expanded_sources.occurrence_budget;
    prepared.static_prop_poses = expanded_sources.static_prop_poses;
    prepared.static_prop_bindings = expanded_sources.static_prop_bindings;
    prepared.material_sources = expanded_sources.material_sources;
    report.diagnostics.push(Diagnostic::info(
        format!(
            "Expanded instances: {}. Source files: {}. Maximum depth: {}.",
            stats.instances, stats.files, stats.max_expansion_depth
        ),
        None,
        None,
    ));
    let materials = if purpose.tracks_materials() {
        prepared
            .material_sources
            .take()
            .map(|sources| sources.original_source_guard(control, MAX_PREVIEW_MATERIAL_METADATA))
            .transpose()
            .map_err(|error| failure(first, error.to_string()))?
            .map(std::sync::Arc::new)
    } else {
        None
    };
    prepared.dependencies = Some(DependencyGuard {
        source: source.clone(),
        files: expanded_sources.files,
        refused_files: expanded_sources.refused_files,
        missing_files: expanded_sources.missing_files,
        unusable_files: expanded_sources.unusable_files,
        has_unread_files: expanded_sources.has_unread_files,
        materials,
    });
    prepared.stats = Some(stats);
    prepared.vmf = Cow::Owned(expanded);
    if prepared.brush_model_preparation() == BrushModelPreparation::Deferred {
        report.diagnostics.push(Diagnostic::info(
            BRUSH_MODEL_PREPARATION_DEFERRED,
            None,
            None,
        ));
    }
    Ok(prepared)
}

fn validate_precise(vmf: &Vmf, control: &Control) -> Result<(), String> {
    for solid in vmf.solids() {
        control.checkpoint()?;
        map_core::brush::validate_precise(solid)
            .map_err(|error| format!("Brush {}: {error}", solid.id))?;
    }
    Ok(())
}
