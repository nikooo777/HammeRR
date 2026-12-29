use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use compiler::{
    vscripts,
    water_dependencies::{self, DependencyRole},
};
use map_core::checks::{Location, Report, Severity};
use source_formats::{
    bsp::{Bsp, DetailProps, PakArchive, PakEntry, PakLimits},
    fgd::Catalog,
    gamefs::{GameFs, Mount, MountedPath, asset_relative},
    keyvalues::{self, Node},
    mdl::REQUIRED_MESH,
    model, sound,
    vmf::{
        Entity, Vmf,
        portable::{LEGACY_VTX, MapAssets, asset_path, required_base},
    },
    vmt::{self, Material},
};

use crate::bounded_file::Source;

mod particles;
mod soundscapes;

fn companion_stem(path: &str) -> Option<&str> {
    REQUIRED_MESH
        .into_iter()
        .chain(LEGACY_VTX)
        .chain([".phy"])
        .find_map(|suffix| path.strip_suffix(suffix))
}

fn effect_field(class: &str, key: &str) -> Option<&'static str> {
    match (class, key.to_ascii_lowercase().as_str()) {
        ("env_spritetrail", "spritename") => Some("sprite"),
        ("point_tesla", "m_soundname") => Some("sound"),
        ("env_screenoverlay", name)
            if name
                .strip_prefix("overlayname")
                .is_some_and(|slot| matches!(slot.as_bytes(), [b'1'..=b'9'] | b"10")) =>
        {
            Some("material")
        }
        ("vgui_screen", "overlaymaterial") | ("material_modify_control", "materialname") => {
            Some("material")
        }
        ("env_effectscript", "scriptfile") | ("env_speaker", "rulescript") => Some("script"),
        ("logic_choreographed_scene", "scenefile" | "resumescenefile") => Some("scene"),
        _ => None,
    }
}

#[derive(Default, Clone)]
pub(in crate::session) struct Sources {
    pub bsp: Option<crate::path_claims::Claim>,
    pub roots: Vec<PathBuf>,
}

pub(in crate::session) struct Prepared {
    pub assets: Arc<MapAssets>,
    guards: Vec<(Arc<GameFs>, compiler::asset_sources::AssetSourceGuard)>,
    bsp: Option<Source>,
}

impl Prepared {
    pub fn verify(&self) -> Result<(), String> {
        for (game, guard) in &self.guards {
            guard
                .verify_sources(game, &compiler::Control::default())
                .map_err(|e| e.to_string())?;
        }
        if let Some(source) = &self.bsp {
            source.verify().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

struct Package {
    game: Arc<GameFs>,
    base: Arc<GameFs>,
    roots: Arc<GameFs>,
    captures: [compiler::asset_sources::BuildMaterialSources; 3],
    assets: BTreeMap<String, Vec<u8>>,
    base_paths: BTreeSet<String>,
    read_bytes: usize,
}

fn retain_asset(
    assets: &mut BTreeMap<String, Vec<u8>>,
    path: String,
    bytes: Vec<u8>,
) -> Result<(), String> {
    let previous = assets.get(&path).map_or(0, Vec::len);
    let total = assets.values().map(Vec::len).sum::<usize>() - previous + bytes.len();
    if total > PakLimits::default().max_total_bytes
        || (!assets.contains_key(&path) && assets.len() >= PakLimits::default().max_entries)
    {
        return Err(format!(
            "Portable asset budget exceeded while adding {path}"
        ));
    }
    assets.insert(path, bytes);
    Ok(())
}

impl Package {
    fn read(&mut self, path: &str, from: &str, maximum: usize) -> Result<Option<Vec<u8>>, String> {
        let maximum = maximum.min(PakLimits::default().max_entry_bytes);
        self.roots
            .validate_case_identity(path)
            .map_err(|e| format!("{from} → {path}: {e}"))?;
        self.game
            .validate_case_identity(path)
            .map_err(|e| format!("{from} → {path}: {e}"))?;
        let root = self.captures[0]
            .read_asset(&self.roots, path, maximum)
            .map(|asset| asset.map(|asset| asset.bytes().to_vec()))
            .map_err(|error| format!("{from} → {path}: {error}"))?;
        let bytes = match root {
            Some(bytes) => Some(bytes),
            None => match self.assets.get(path) {
                Some(bytes) if bytes.len() > maximum => {
                    return Err(format!("{from} → {path}: exceeds {maximum} bytes"));
                }
                Some(bytes) => Some(bytes.clone()),
                None => self.captures[1]
                    .read_asset(&self.game, path, maximum)
                    .map(|asset| asset.map(|asset| asset.bytes().to_vec()))
                    .map_err(|error| format!("{from} → {path}: {error}"))?,
            },
        };
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        self.read_bytes = self
            .read_bytes
            .checked_add(bytes.len())
            .ok_or("Portable dependency read budget overflow")?;
        if self.read_bytes > 512 * 1024 * 1024 {
            return Err("Portable dependencies exceed the 512 MiB source-read budget".into());
        }
        let official = if self.assets.contains_key(path) {
            false
        } else {
            self.matches_base(path, &bytes)?
        };
        if official {
            self.base_paths.insert(path.into());
        } else {
            retain_asset(&mut self.assets, path.into(), bytes.clone())?;
            self.base_paths.remove(path);
        }
        Ok(Some(bytes))
    }

    fn matches_base(&self, path: &str, bytes: &[u8]) -> Result<bool, String> {
        Ok(self.captures[2]
            .read_asset(&self.base, path, PakLimits::default().max_entry_bytes)
            .map_err(|e| format!("Base-game dependency {path}: {e}"))?
            .as_ref()
            .is_some_and(|asset| asset.bytes() == bytes))
    }

    fn base_preloaded(&mut self, manifest: &str) -> Result<BTreeSet<String>, String> {
        Ok(
            match self.captures[2]
                .read_asset(&self.base, manifest, sound::MAX_SCRIPT_BYTES)
                .map_err(|e| format!("Base sound manifest: {e}"))?
            {
                Some(asset) => {
                    let text = std::str::from_utf8(asset.bytes()).map_err(|e| e.to_string())?;
                    sound::manifest_scripts(text)
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .filter(|script| script.preload)
                        .map(|script| script.path)
                        .collect::<BTreeSet<_>>()
                }
                None => BTreeSet::new(),
            },
        )
    }
}

enum Input<'a> {
    Package(&'a mut Package),
    Mounted {
        game: &'a GameFs,
        remaining: usize,
        lookups: usize,
    },
}

const MAX_CATALOG_CUES: usize = 32768;
type Cues = BTreeMap<String, Option<Vec<String>>>;
type Surfaces = BTreeMap<String, Vec<Node>>;

#[derive(Default)]
struct Details {
    dictionary: String,
    atlas: String,
    brushes: BTreeSet<String>,
    types: BTreeSet<String>,
    pending: Option<(String, Location)>,
}

pub(in crate::session) struct Collection<'a> {
    input: Input<'a>,
    source: Option<&'a Path>,
    destination: Option<&'a Path>,
    location: Location,
    queued: BTreeSet<String>,
    pending: VecDeque<(String, String, Location)>,
    entity_models: BTreeMap<String, Location>,
    model_checksums: BTreeMap<String, i32>,
    emission: Option<String>,
    details: Details,
    surfaces: Option<Result<Surfaces, String>>,
    surface_uses: BTreeSet<String>,
    smoke_sequences: BTreeSet<String>,
    registry_sources: BTreeSet<String>,
    cues: Option<Result<Cues, String>>,
    sound_sources: BTreeSet<String>,
    soundscapes: Option<Result<Arc<soundscapes::Catalog>, String>>,
    used_soundscapes: BTreeSet<(String, usize)>,
    particles: particles::Dependencies,
}

impl<'a> Collection<'a> {
    fn new(input: Input<'a>, source: Option<&'a Path>, destination: Option<&'a Path>) -> Self {
        Self {
            input,
            source,
            destination,
            location: Location::default(),
            queued: BTreeSet::new(),
            pending: VecDeque::new(),
            entity_models: BTreeMap::new(),
            model_checksums: BTreeMap::new(),
            emission: None,
            details: Details::default(),
            surfaces: None,
            surface_uses: BTreeSet::new(),
            smoke_sequences: BTreeSet::new(),
            registry_sources: BTreeSet::new(),
            cues: None,
            sound_sources: BTreeSet::new(),
            soundscapes: None,
            used_soundscapes: BTreeSet::new(),
            particles: particles::Dependencies::default(),
        }
    }

    pub(in crate::session) fn mounted(game: &'a GameFs, source: Option<&'a Path>) -> Self {
        Self::new(
            Input::Mounted {
                game,
                remaining: 256 * 1024 * 1024,
                lookups: 16384,
            },
            source,
            None,
        )
    }

    fn path(&self, path: &str) -> std::io::Result<String> {
        match self.input {
            Input::Package(_) => asset_path(path),
            Input::Mounted { .. } => asset_relative(path),
        }
    }

    fn enqueue(&mut self, path: String, from: impl Into<String>) -> Result<(), String> {
        let path = self.path(&path).map_err(|error| error.to_string())?;
        if self.queued.contains(&path) {
            return Ok(());
        }
        if let Some(stem) = companion_stem(&path) {
            self.enqueue(format!("{stem}.mdl"), path.as_str())?;
        }
        if self.queued.len() >= PakLimits::default().max_entries {
            return Err("Dependency graph exceeds 4096 resources".into());
        }
        self.queued.insert(path.clone());
        self.pending
            .push_back((path, from.into(), self.location.clone()));
        Ok(())
    }

    fn read(&mut self, path: &str, from: &str) -> Result<Vec<u8>, String> {
        let maximum = match self.input {
            _ if path.ends_with(".vmt") => water_dependencies::MAX_MATERIAL_BYTES,
            Input::Package(_) => PakLimits::default().max_entry_bytes,
            Input::Mounted { .. } => source_formats::mdl::MAX_MODEL_BYTES,
        };
        self.read_required(path, from, maximum)
    }

    fn read_required(&mut self, path: &str, from: &str, maximum: usize) -> Result<Vec<u8>, String> {
        self.read_optional(path, from, maximum)?
            .ok_or_else(|| format!("Missing dependency: {from} → {path}"))
    }

    fn read_optional(
        &mut self,
        path: &str,
        from: &str,
        maximum: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        match &mut self.input {
            Input::Package(package) => package.read(path, from, maximum),
            Input::Mounted {
                game, remaining, ..
            } => {
                let data = game
                    .read_limited(path, maximum.min(*remaining))
                    .map_err(|e| format!("{from} → {path} ({remaining} check bytes left): {e}"))?;
                if let Some(bytes) = &data {
                    *remaining -= bytes.len();
                }
                Ok(data)
            }
        }
    }

    fn exists(&mut self, path: &str, from: &str) -> Result<bool, String> {
        match &mut self.input {
            Input::Package(package) => Ok(package
                .read(path, from, PakLimits::default().max_entry_bytes)?
                .is_some()),
            Input::Mounted { game, lookups, .. } => {
                *lookups = lookups
                    .checked_sub(1)
                    .ok_or_else(|| format!("Dependency lookup limit reached at {from} → {path}"))?;
                game.contains(path)
                    .map_err(|e| format!("{from} → {path}: {e}"))
            }
        }
    }

    fn map_script(
        &mut self,
        script_path: impl Fn(&Path) -> Result<String, String>,
        global: &[String],
        limit: usize,
    ) -> Result<Option<(String, Vec<u8>)>, String> {
        let Some(map) = self.source.or(self.destination) else {
            return Ok(None);
        };
        let source = script_path(map)?;
        let target = script_path(self.destination.unwrap_or(map))?;
        let Some(script) =
            source_formats::vmf::portable::map_script(&source, &target, global, |path| {
                self.read_optional(path, "map script", limit)
            })?
        else {
            return Ok(None);
        };
        self.path(&source).map_err(|error| error.to_string())?;
        self.path(&target).map_err(|error| error.to_string())?;
        if source != target
            && let Input::Package(package) = &mut self.input
        {
            package.assets.remove(&source);
            package.base_paths.remove(&source);
            if script.copy_to_target {
                retain_asset(&mut package.assets, target.clone(), script.bytes.clone())?;
            }
        }
        self.registry_sources.insert(source);
        self.registry_sources.insert(target.clone());
        Ok(Some((target, script.bytes)))
    }

    fn script_files(&mut self, value: &str, from: &str) -> Result<(), String> {
        if matches!(self.input, Input::Package(_)) {
            return Err(format!(
                "{from}: portable maps cannot include runtime scripts"
            ));
        }
        for path in vscripts::files(value).map_err(|e| format!("{from}: {e}"))? {
            self.enqueue(path, from)?;
        }
        Ok(())
    }

    fn world(&mut self, vmf: &Vmf) -> Result<(), String> {
        let material = vmf.world.properties.get("detailmaterial");
        self.details.atlas = vmt::material_path(DetailProps::sprite_material_name(material));
        self.details.dictionary = compiler::generated_detail_dictionary_path(vmf)?;
        let emission = compiler::material_emission_file_field(&vmf.world.properties)?
            .filter(|path| !path.trim().is_empty())
            .map(|path| {
                compiler::validate_material_emission_file(path)?;
                self.path(path.trim()).map_err(|e| e.to_string())
            })
            .transpose()?;
        if let Some(path) = emission {
            self.emission = Some(path.clone());
            self.enqueue(path, "world emission file")?;
        }
        if let Some(sky) = vmf
            .world
            .properties
            .get("skyname")
            .filter(|value| !value.is_empty())
        {
            for suffix in compiler::sky_assets::SUFFIXES {
                self.enqueue(
                    vmt::material_path(&format!("skybox/{sky}{suffix}")),
                    "world skyname",
                )?;
            }
        }
        if vmf
            .world
            .properties
            .get("detailvbsp")
            .is_some_and(|value| !value.trim().is_empty())
        {
            self.enqueue(self.details.dictionary.clone(), "world detailvbsp")?;
        }
        if material.is_some_and(|name| !name.is_empty()) {
            self.enqueue(self.details.atlas.clone(), "world detailmaterial")?;
        }
        for value in vmf
            .world
            .properties
            .get_all("vscripts")
            .filter(|v| !v.is_empty())
        {
            self.location.property = Some("vscripts".into());
            self.script_files(value, "world vscripts")?;
            self.location.property = None;
        }
        Ok(())
    }

    fn brush_material(&mut self, path: String, from: impl Into<String>) -> Result<(), String> {
        self.enqueue(path.clone(), from)?;
        self.details.brushes.insert(path);
        Ok(())
    }

    fn detail_assets(&mut self, from: &str) -> Result<(), String> {
        let details = std::mem::take(&mut self.details);
        let path = &details.dictionary;
        let bytes =
            self.read_required(path, from, compiler::MAX_GENERATED_DETAIL_DICTIONARY_BYTES)?;
        let nodes = compiler::parse_generated_detail_dictionary(&bytes)
            .map_err(|error| format!("{path}: {error}"))?;
        let mut found = BTreeSet::new();
        let mut sprites = false;
        for node in nodes {
            let name = node.key.to_ascii_lowercase();
            if !details.types.contains(&name) {
                continue;
            }
            if !found.insert(name) {
                return Err(format!("{path}: duplicate detail type {}", node.key));
            }
            let groups = node
                .children()
                .ok_or_else(|| format!("{path}: detail type {} requires a block", node.key))?;
            for fields in groups
                .iter()
                .filter_map(Node::children)
                .flatten()
                .filter_map(Node::children)
            {
                for field in fields {
                    if field.key.eq_ignore_ascii_case("sprite") {
                        sprites = true;
                    } else if field.key.eq_ignore_ascii_case("model") {
                        let model =
                            source_formats::mdl::model_path(field.as_str().unwrap_or_default())
                                .map_err(|error| format!("{path}: {error}"))?;
                        self.enqueue(model, path)?;
                    }
                }
            }
        }
        if let Some(missing) = details.types.difference(&found).next() {
            return Err(format!("{path}: missing detail type {missing}"));
        }
        if sprites {
            self.enqueue(details.atlas, path)?;
        }
        Ok(())
    }

    fn entity(
        &mut self,
        entity: &Entity,
        catalog: &Catalog,
        missing_model: bool,
        mut report: Option<&mut Report>,
    ) -> Result<(), String> {
        for (index, connection) in entity.connections.iter().flatten().enumerate() {
            let mut fields = connection.fields();
            let Some(input) = fields.nth(1) else {
                continue;
            };
            let script = map_core::connections::runs_script(input);
            if script && matches!(self.input, Input::Package(_)) {
                self.location.connection = Some(index);
                return Err(format!(
                    "Entity {} {} → {input}: runtime script dependencies are unsupported",
                    entity.id, connection.output
                ));
            }
            if input.eq_ignore_ascii_case("RunScriptFile") {
                self.location.connection = Some(index);
                let from = format!("entity {} {} → {input}", entity.id, connection.output);
                let path = vscripts::file(fields.next().unwrap_or_default())
                    .map_err(|e| format!("{from}: {e}"))?;
                self.enqueue(path, from)?;
                self.location.connection = None;
            }
            if let Some(report) = report.as_deref_mut()
                && (script
                    || input.eq_ignore_ascii_case("CallScriptFunction")
                    || input.eq_ignore_ascii_case("AddOutput")
                    || input.eq_ignore_ascii_case("Command"))
            {
                report.add(
                    if input.eq_ignore_ascii_case("RunScriptCode") {
                        Severity::Warning
                    } else {
                        Severity::Info
                    },
                    "asset_dependency",
                    &Location {
                        connection: Some(index),
                        ..self.location.clone()
                    },
                    format!(
                        "{} → {input}: check assets chosen at runtime in CS:S.",
                        connection.output
                    ),
                    None,
                );
            }
        }
        let class = entity
            .properties
            .get("classname")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let class = class.as_str();
        let detail_sprite = class == "prop_detail_sprite";
        if detail_sprite {
            self.enqueue(
                self.details.atlas.clone(),
                format!("entity {} detail sprite", entity.id),
            )?;
        }
        if let Some((_, message)) = compiler::instances::unresolved_parameter(entity) {
            return Err(message);
        }
        if class == "func_instance" && matches!(self.input, Input::Package(_)) {
            return Err(format!(
                "Entity {}: portable sharing of external VMF instances is not yet supported",
                entity.id
            ));
        }
        if matches!(class, "move_rope" | "keyframe_rope") {
            self.enqueue(
                vmt::material_path(&render::ropes::material_name(entity)?),
                format!("entity {} rope material", entity.id),
            )?;
        }
        if sound::uses_soundscape(class)
            && entity
                .properties
                .get("soundscape")
                .is_none_or(|name| name.trim().is_empty())
        {
            self.location.property = Some("soundscape".into());
            return Err(format!("Entity {} needs a soundscape name", entity.id));
        }
        if class == "info_particle_system" {
            self.location.property = Some("effect_name".into());
            crate::session::particles::validate_particle_entity(entity)?;
            if entity
                .properties
                .get("effect_name")
                .is_none_or(|name| name.trim().is_empty())
            {
                return Err(format!("Entity {} needs a particle system name", entity.id));
            }
        }
        let water_transition = map_core::overlay::water::is_transition(entity);
        if water_transition && map_core::overlay::water::has_transition_data(entity) {
            for projection in map_core::overlay::water::parse(entity)
                .map_err(|error| format!("Entity {} water transition: {error}", entity.id))?
            {
                self.enqueue(
                    vmt::material_path(&projection.options.material),
                    format!("entity {} water transition material", entity.id),
                )?;
            }
        }
        let definition = catalog.class(class);
        if matches!(self.input, Input::Package(_))
            && definition.is_none()
            && !compiler::decals::is_class(class)
            && !detail_sprite
            && !water_transition
        {
            return Err(format!(
                "Entity {} class {class}: load its entity definitions before collecting portable dependencies",
                entity.id
            ));
        }
        let mut script_note = false;
        for (key, value) in entity.properties.iter() {
            if value.is_empty() || missing_model && key.eq_ignore_ascii_case("model") {
                continue;
            }
            self.location.property = Some(key.into());
            let kind = effect_field(class, key).or_else(|| {
                definition
                    .and_then(|definition| definition.property(key))
                    .map(|property| property.kind.as_str())
            });
            let from = format!("entity {} {key}", entity.id);
            if key.eq_ignore_ascii_case("vscripts") {
                self.script_files(value, &from)?;
            }
            if let Some(report) = report.as_deref_mut()
                && (key.eq_ignore_ascii_case("vscripts")
                    || key.eq_ignore_ascii_case("thinkfunction"))
            {
                if !script_note {
                    report.add(
                        Severity::Info,
                        "asset_dependency",
                        &self.location,
                        format!("{from}: check callbacks and assets loaded by scripts in CS:S."),
                        None,
                    );
                    script_note = true;
                }
                continue;
            }
            if matches!(kind, Some("script" | "scene")) || key.eq_ignore_ascii_case("thinkfunction")
            {
                return Err(format!(
                    "{from}: runtime script or choreography dependencies are unsupported"
                ));
            }
            if class == "env_smokestack" && key.eq_ignore_ascii_case("SmokeMaterial") {
                self.smoke_material(value, &from)?;
            } else if matches!(class, "color_correction" | "color_correction_volume")
                && key.eq_ignore_ascii_case("filename")
            {
                self.enqueue(asset_relative(value).map_err(|e| e.to_string())?, from)?;
            } else if matches!(kind, Some("soundscape"))
                || sound::uses_soundscape(class) && key.eq_ignore_ascii_case("soundscape")
            {
                self.soundscape(value, &from)?;
            } else if matches!(kind, Some("particlesystem"))
                || class == "info_particle_system" && key.eq_ignore_ascii_case("effect_name")
            {
                self.particle(value, &from)?;
            } else if (key.eq_ignore_ascii_case("model")
                || matches!(kind, Some("studio" | "sprite")))
                && !value.starts_with('*')
            {
                if value.to_ascii_lowercase().ends_with(".mdl") {
                    let path = asset_relative(value).map_err(|e| e.to_string())?;
                    self.enqueue(path.clone(), from)?;
                    if !map_core::light::is_not_compiled_as_entity(class) {
                        self.entity_models
                            .entry(path)
                            .or_insert_with(|| self.location.clone());
                    }
                } else {
                    self.enqueue(crate::sprite_resource::material_path(value)?, from)?;
                }
            } else if matches!(kind, Some("material" | "decal"))
                || (class == "info_overlay" || water_transition)
                    && key.eq_ignore_ascii_case("material")
                || compiler::decals::is_class(class)
                    && key.eq_ignore_ascii_case(compiler::decals::TEXTURE_KEY)
            {
                self.enqueue(vmt::material_path(value), from)?;
            } else if matches!(kind, Some("sound")) {
                self.sound_reference(value, &from)?;
            }
        }
        Ok(())
    }

    fn next(&mut self) -> Option<Result<(), String>> {
        while let Some((path, from, location)) = self.pending.pop_front() {
            if path == self.details.dictionary {
                self.details.pending = Some((from, location));
                continue;
            }
            self.location = location;
            return Some(self.process(&path, &from));
        }
        let (from, location) = self.details.pending.take()?;
        self.location = location;
        Some(self.detail_assets(&from))
    }

    fn warn(&self, report: &mut Report, error: String) {
        report.add(
            Severity::Warning,
            "asset_dependency",
            &self.location,
            error,
            None,
        );
    }

    pub(in crate::session) fn check_world(&mut self, vmf: &Vmf, report: &mut Report) {
        self.location = Location {
            path: "world".into(),
            ..Default::default()
        };
        if let Err(error) = self.world(vmf) {
            self.warn(report, error);
        }
        if let Err(error) = self.prepare_particles(vmf) {
            self.warn(report, error);
        }
        if let Err(error) = self.prepare_level_sounds() {
            self.cues = Some(Err(error.clone()));
            self.warn(report, error);
        }
        if let Err(error) = self.surface_property("default", "map surface defaults") {
            self.warn(report, error);
        }
    }

    pub(in crate::session) fn check_entity(
        &mut self,
        entity: &Entity,
        catalog: &Catalog,
        missing_model: bool,
        location: &Location,
        report: &mut Report,
    ) {
        self.location = location.clone();
        if let Err(error) = self.entity(entity, catalog, missing_model, Some(report)) {
            self.warn(
                report,
                format!(
                    "{error}. The dependency check for entity {} is incomplete.",
                    entity.id
                ),
            );
        }
    }

    pub(in crate::session) fn check_face(
        &mut self,
        path: &str,
        location: &Location,
        report: &mut Report,
    ) {
        self.location = location.clone();
        if let Err(error) = self.brush_material(path.into(), "brush material") {
            self.warn(report, error);
        }
    }

    pub(in crate::session) fn finish_checks(mut self, report: &mut Report) {
        while let Some(result) = self.next() {
            if let Err(error) = result {
                self.warn(report, error);
            }
        }
    }

    fn sound_reference(&mut self, value: &str, from: &str) -> Result<(), String> {
        let lower = value.to_ascii_lowercase();
        if lower.ends_with(".wav") || lower.ends_with(".mp3") {
            self.enqueue_audio(value, from)
        } else {
            self.sound_cue(value, from)
        }
    }

    fn enqueue_audio(&mut self, value: &str, from: impl Into<String>) -> Result<(), String> {
        let from = from.into();
        let path = sound::dependency_path(value).map_err(|e| format!("{from}: {e}"))?;
        self.enqueue(path, from)
    }

    fn smoke_material(&mut self, value: &str, from: &str) -> Result<(), String> {
        let raw = asset_relative(value).map_err(|error| format!("{from}: {error}"))?;
        let stem = raw.strip_suffix(".vmt").unwrap_or(&raw);
        if !stem.is_ascii() || stem.ends_with('/') || stem.is_empty() {
            return Err(format!("{from}: expected an ASCII smoke material name"));
        }
        let primary = crate::sprite_resource::material_path(&format!("{stem}.vmt"))?;
        self.enqueue(primary, from)?;
        let prefix = &stem[..stem.len() - 1];
        if !self.smoke_sequences.insert(prefix.to_owned()) {
            return Ok(());
        }
        for index in 1..=PakLimits::default().max_entries {
            let frame = format!("{prefix}{index}.vmt");
            if !self.exists(&format!("materials/{frame}"), from)? {
                return Ok(());
            }
            self.enqueue(crate::sprite_resource::material_path(&frame)?, from)?;
        }
        Err(format!(
            "{from}: smoke sequence exceeds the dependency limit"
        ))
    }

    fn prepare_level_sounds(&mut self) -> Result<(), String> {
        let Some((path, bytes)) =
            self.map_script(sound::level_script_path, &[], sound::MAX_SCRIPT_BYTES)?
        else {
            return Ok(());
        };
        let overrides = sound::level_overrides(&path, &bytes)?;
        let mut cues = self.load_cues(bytes.len())?;
        for cue in overrides {
            for wave in &cue.waves {
                self.enqueue_audio(wave, format!("{path} → sound {}", cue.name))?;
            }
            cues.insert(cue.name.to_ascii_lowercase(), Some(cue.waves));
            if cues.len() > MAX_CATALOG_CUES {
                return Err(format!("Sound catalog exceeds {MAX_CATALOG_CUES} cues"));
            }
        }
        self.cues = Some(Ok(cues));
        Ok(())
    }

    fn load_cues(&mut self, level_bytes: usize) -> Result<Cues, String> {
        let manifest = "scripts/game_sounds_manifest.txt";
        let bytes = self.read(manifest, "map")?;
        let mut total = bytes.len() + level_bytes;
        let base_preloaded = match &mut self.input {
            Input::Package(package) => package.base_preloaded(manifest)?,
            Input::Mounted { .. } => BTreeSet::new(),
        };
        let text = std::str::from_utf8(&bytes).map_err(|e| format!("{manifest}: {e}"))?;
        let paths = sound::manifest_scripts(text).map_err(|e| format!("{manifest}: {e}"))?;
        self.sound_sources.insert(manifest.into());
        let preloaded = paths
            .iter()
            .filter(|script| script.preload)
            .map(|script| script.path.clone())
            .collect::<BTreeSet<_>>();
        let mut cues = BTreeMap::new();
        for script in paths {
            let path = script.path;
            if !self.sound_sources.insert(path.clone()) {
                continue;
            }
            let bytes = self.read(&path, manifest)?;
            total += bytes.len();
            if total > 32 * 1024 * 1024 {
                return Err("Sound scripts exceed 32 MiB".into());
            }
            let text = std::str::from_utf8(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let custom_preload = match &mut self.input {
                Input::Package(package) => {
                    preloaded.contains(&path)
                        && (!base_preloaded.contains(&path)
                            || !package.matches_base(&path, &bytes)?)
                }
                Input::Mounted { .. } => false,
            };
            for cue in sound::parse_script(text).map_err(|e| format!("{path}: {e}"))? {
                if custom_preload {
                    for wave in &cue.waves {
                        self.enqueue_audio(wave, format!("preload file {path} → {}", cue.name))?;
                    }
                }
                let key = cue.name.to_ascii_lowercase();
                if let std::collections::btree_map::Entry::Vacant(entry) = cues.entry(key.clone()) {
                    entry.insert(Some(cue.waves));
                } else {
                    cues.insert(key, None);
                }
                if cues.len() > MAX_CATALOG_CUES {
                    return Err(format!("Sound catalog exceeds {MAX_CATALOG_CUES} cues"));
                }
            }
        }
        Ok(cues)
    }

    fn sound_cue(&mut self, name: &str, from: &str) -> Result<(), String> {
        if name.is_empty() {
            return Ok(());
        }
        if self.cues.is_none() {
            self.cues = Some(self.load_cues(0));
        }
        let waves = self
            .cues
            .as_ref()
            .map(Result::as_ref)
            .transpose()
            .map_err(|error| format!("{from}: {error}"))?
            .and_then(|cues| cues.get(&name.to_ascii_lowercase()))
            .ok_or_else(|| format!("{from}: unresolved sound cue {name}"))?
            .as_ref()
            .ok_or_else(|| format!("{from}: ambiguous sound cue {name}"))?
            .clone();
        if waves.is_empty() {
            return Err(format!("{from}: sound cue {name} has no declared waves"));
        }
        for wave in waves {
            self.enqueue_audio(&wave, format!("{from} → sound {name}"))?;
        }
        Ok(())
    }

    fn load_surfaces(&mut self) -> Result<Surfaces, String> {
        let manifest = "scripts/surfaceproperties_manifest.txt";
        let bytes = self.read(manifest, "map")?;
        self.registry_sources.insert(manifest.into());
        let text = std::str::from_utf8(&bytes).map_err(|e| format!("{manifest}: {e}"))?;
        let paths = compiler::surface_property_definition_paths(text)?;
        let mut surfaces = BTreeMap::<String, Vec<Node>>::new();
        let mut total = bytes.len();
        for path in paths {
            let path = self.path(&path).map_err(|e| e.to_string())?;
            let bytes = self.read(&path, manifest)?;
            total += bytes.len();
            if total > 8 * 1024 * 1024 {
                return Err("Surface definitions exceed 8 MiB".into());
            }
            self.registry_sources.insert(path.clone());
            let text = std::str::from_utf8(&bytes).map_err(|e| format!("{path}: {e}"))?;
            let nodes =
                keyvalues::parse_bounded(text, 2, 65536).map_err(|e| format!("{path}: {e}"))?;
            for node in nodes {
                let fields = node
                    .children()
                    .ok_or_else(|| format!("{path}: surface {} requires a block", node.key))?;
                surfaces
                    .entry(node.key.to_ascii_lowercase())
                    .or_default()
                    .extend_from_slice(fields);
            }
            if surfaces.len() > 4096 {
                return Err("Surface definitions exceed 4096 names".into());
            }
        }
        Ok(surfaces)
    }

    fn surface_property(&mut self, name: &str, from: &str) -> Result<(), String> {
        if self.surfaces.is_none() {
            self.surfaces = Some(self.load_surfaces());
        }
        let mut pending = vec![name.to_ascii_lowercase()];
        while let Some(name) = pending.pop() {
            if !self.surface_uses.insert(name.clone()) {
                continue;
            }
            let fields = self
                .surfaces
                .as_ref()
                .map(Result::as_ref)
                .transpose()
                .map_err(|error| format!("{from}: {error}"))?
                .and_then(|surfaces| surfaces.get(&name))
                .ok_or_else(|| format!("{from}: undefined surface property {name}"))?
                .clone();
            for field in fields {
                let value = field
                    .as_str()
                    .ok_or_else(|| format!("{from}: nested surface declaration {}", field.key))?;
                let key = field.key.to_ascii_lowercase();
                if key == "base" {
                    pending.push(value.to_ascii_lowercase());
                } else if [
                    "stepleft",
                    "stepright",
                    "bulletimpact",
                    "scraperough",
                    "scrapesmooth",
                    "impacthard",
                    "impactsoft",
                    "rolling",
                    "break",
                    "strain",
                ]
                .contains(&key.as_str())
                {
                    self.sound_cue(value, &format!("{from} → surface {name}"))?;
                }
            }
        }
        Ok(())
    }

    fn material_nodes(&mut self, fields: &[Node], from: &str, liquid: bool) -> Result<(), String> {
        for field in fields {
            if let Some(value) = field.as_str() {
                let key = field.key.to_ascii_lowercase();
                if key == "$surfaceprop" || key == "$surfaceprop2" {
                    self.surface_property(value, from)?;
                } else if let Some(role) = water_dependencies::material_dependency(&key, value) {
                    if value.trim().is_empty() {
                        return Err(format!("Empty resource declaration: {from} → {key}"));
                    }
                    let runtime_target = value.to_ascii_lowercase().starts_with("_rt_");
                    match role {
                        DependencyRole::PatchInclude
                        | DependencyRole::CompilerMaterial
                        | DependencyRole::RuntimeMaterial => {
                            self.enqueue(vmt::material_path(value), from)?;
                        }
                        DependencyRole::CubemapTexture if liquid || !runtime_target => {
                            for hdr in [false, true] {
                                let Some(path) = vmt::cubemap_path_if_supported(value, hdr)
                                    .map_err(|error| format!("{from} → {key}: {error}"))?
                                else {
                                    if hdr && !liquid {
                                        continue;
                                    }
                                    return Err(format!(
                                        "{from} → {key}: cubemap name exceeds the 259-byte native path limit"
                                    ));
                                };
                                if !self.queued.contains(&path)
                                    && (!hdr || liquid || self.exists(&path, from)?)
                                {
                                    self.enqueue(path, from)?;
                                }
                            }
                        }
                        _ if runtime_target => {}
                        _ => self.enqueue(vmt::texture_path(value), from)?,
                    }
                }
            } else if let Some(children) = field.children() {
                if field.key.eq_ignore_ascii_case("proxies") {
                    for proxy in children {
                        if ![
                            "animatedtexture",
                            "texturescroll",
                            "texturetransform",
                            "sine",
                            "linearamp",
                            "equals",
                            "add",
                            "multiply",
                            "subtract",
                            "divide",
                            "clamp",
                            "abs",
                            "frac",
                            "int",
                            "exponential",
                            "selectfirstifnonzero",
                            "lessorequal",
                            "materialmodify",
                            "materialmodifyanimated",
                            "playerproximity",
                            "waterlod",
                        ]
                        .iter()
                        .any(|name| proxy.key.eq_ignore_ascii_case(name))
                        {
                            return Err(format!(
                                "Unsupported dynamic material dependency: {from} → proxy {}",
                                proxy.key
                            ));
                        }
                    }
                } else {
                    self.material_nodes(children, from, liquid)?;
                }
            }
        }
        Ok(())
    }

    fn process(&mut self, path: &str, from: &str) -> Result<(), String> {
        if self.registry_sources.contains(path) || self.sound_sources.contains(path) {
            return Ok(());
        }
        if path.ends_with(".vmt") {
            let mut material = self.resolve_material(path, from)?;
            if !self.details.dictionary.is_empty()
                && self.details.brushes.contains(path)
                && let Some(name) = material
                    .get("%detailtype")
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
            {
                self.details.types.insert(name.to_ascii_lowercase());
                self.enqueue(self.details.dictionary.clone(), path)?;
            }
            let water = water_dependencies::is_water_shader(&material.shader);
            let liquid = water || material.compile_flag("%compileslime");
            if water && material.get("$normalmap").is_none() {
                self.enqueue(
                    vmt::texture_path(water_dependencies::DEFAULT_NORMAL_MAP),
                    path,
                )?;
            }
            if matches!(self.input, Input::Mounted { .. }) {
                let mut fields = material
                    .params
                    .into_iter()
                    .map(|(key, value)| Node::string(key, value))
                    .collect::<Vec<_>>();
                fields.append(&mut material.blocks);
                return self.material_nodes(&fields, path, liquid);
            }
            let bytes = self.read(path, from)?;
            let text = std::str::from_utf8(&bytes).map_err(|error| format!("{path}: {error}"))?;
            let nodes = keyvalues::parse_lenient_bounded(text, 64, 4096)
                .map_err(|error| format!("{path}: {error}"))?;
            return self.material_nodes(&nodes, path, liquid);
        }
        if path.ends_with(".nut") {
            let bytes = self.read_required(path, from, PakLimits::default().max_entry_bytes)?;
            return vscripts::validate_source(path, &bytes);
        }
        if matches!(self.input, Input::Mounted { .. })
            && matches!(
                path.rsplit_once('.').map(|(_, ext)| ext),
                Some("vtf" | "wav" | "mp3" | "raw" | "rad")
            )
        {
            return if self.exists(path, from)? {
                Ok(())
            } else {
                Err(format!("Missing dependency: {from} → {path}"))
            };
        }
        let bytes = self.read(path, from)?;
        if let Some(stem) = path.strip_suffix(".mdl") {
            let resources =
                model::material_resources(&bytes).map_err(|error| format!("{path}: {error}"))?;
            self.model_checksums
                .insert(stem.into(), resources.header.checksum);
            if let Some(surface) =
                model::surface_property_name(&bytes).map_err(|e| format!("{path}: {e}"))?
            {
                self.surface_property(&surface, path)?;
            }
            for suffix in REQUIRED_MESH {
                self.enqueue(format!("{stem}{suffix}"), path)?;
            }
            for suffix in LEGACY_VTX.into_iter().chain([".phy"]) {
                let companion = format!("{stem}{suffix}");
                if self.exists(&companion, path)? {
                    self.enqueue(companion, path)?;
                }
            }
            for material in resources.names {
                let mut winner = None;
                for name in model::material_candidates(&material, &resources.directories) {
                    let candidate = vmt::material_path(&name);
                    if self.exists(&candidate, path)? {
                        winner = Some(candidate);
                        break;
                    }
                }
                self.enqueue(
                    winner.ok_or_else(|| format!("Missing model material: {path} → {material}"))?,
                    path,
                )?;
            }
            if let Some(location) = self.entity_models.remove(path) {
                self.location = location;
                let events =
                    model::animation_resources(&bytes).map_err(|e| format!("{path}: {e}"))?;
                let source = format!("{path} animation");
                for sound in events.sounds {
                    self.sound_reference(&sound, &source)?;
                }
                for effect in events.particles {
                    self.particle(&effect, &source)?;
                }
            }
        } else if let Some(stem) = companion_stem(path) {
            let &checksum = self
                .model_checksums
                .get(stem)
                .ok_or_else(|| format!("Cannot check {path} without a valid {stem}.mdl"))?;
            if path.ends_with(".phy") {
                let resources = source_formats::mdl::physics_resources(&bytes, checksum)
                    .map_err(|e| format!("{path}: {e}"))?;
                self.script_nodes(&resources.properties, path)?;
                for model in resources.break_models {
                    self.enqueue(model, path)?;
                }
            } else if path.ends_with(".vvd") {
                model::validate_vvd(&bytes, checksum).map_err(|e| format!("{path}: {e}"))?;
            } else {
                model::validate_vtx_material_dependencies(&bytes, checksum)
                    .map_err(|e| format!("{path}: {e}"))?;
            }
        } else if path.ends_with(".vtx") {
            return Err(format!("Unsupported model companion: {path}"));
        } else if path.ends_with(".pcf") || path.ends_with(".vcd") || path.ends_with(".res") {
            return Err(format!("Cannot resolve dependencies of {path} from {from}"));
        } else if self.emission.as_deref() != Some(path)
            && (path.ends_with(".vbsp") || path.starts_with("scripts/") && path.ends_with(".txt"))
        {
            let text = std::str::from_utf8(&bytes).map_err(|error| format!("{path}: {error}"))?;
            let nodes = keyvalues::parse_lenient_bounded(text, 64, 16384)
                .map_err(|error| format!("{path}: {error}"))?;
            self.script_nodes(&nodes, path)?;
        }
        Ok(())
    }

    fn resolve_material(&mut self, path: &str, from: &str) -> Result<Material, String> {
        Material::load_with_reader(path, &mut |include| {
            self.read(include, if include == path { from } else { path })
                .map(Some)
                .map_err(std::io::Error::other)
        })
        .map_err(|error| format!("{path}: {error}"))?
        .ok_or_else(|| format!("Missing material: {path}"))
    }

    fn script_nodes(&mut self, fields: &[Node], from: &str) -> Result<(), String> {
        for field in fields {
            if let Some(children) = field.children() {
                self.script_nodes(children, from)?;
            } else if let Some(value) = field.as_str() {
                if field.key.eq_ignore_ascii_case("surfaceprop") {
                    self.surface_property(value, from)?;
                } else if value.to_ascii_lowercase().ends_with(".mdl") {
                    self.enqueue(asset_relative(value).map_err(|e| e.to_string())?, from)?;
                } else if field.key.eq_ignore_ascii_case("model")
                    || field.key.eq_ignore_ascii_case("ragdoll")
                {
                    return Err(format!(
                        "{from}: unsupported non-file model dependency {value}"
                    ));
                } else if field.key.eq_ignore_ascii_case("wave") {
                    self.enqueue_audio(value, from)?;
                } else if ["precache_file", "preload_file", "#include", "#base"]
                    .iter()
                    .any(|key| field.key.eq_ignore_ascii_case(key))
                {
                    self.enqueue(asset_relative(value).map_err(|e| e.to_string())?, from)?;
                } else if field.key.eq_ignore_ascii_case("material") {
                    self.enqueue(vmt::material_path(value), from)?;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn collect(
    vmf: &Vmf,
    game: &Arc<GameFs>,
    base: &Arc<GameFs>,
    catalog: &Catalog,
    sources: &Sources,
    source: Option<&Path>,
    destination: Option<&Path>,
) -> Result<Prepared, String> {
    if sources.roots.len() > 32 {
        return Err("Choose at most 32 content roots".into());
    }
    let mut roots = GameFs::default();
    for root in &sources.roots {
        let path = root
            .canonicalize()
            .map_err(|e| format!("{}: {e}", root.display()))?;
        if !path.is_dir() {
            return Err(format!(
                "Content root is not a directory: {}",
                root.display()
            ));
        }
        roots.mounts.push(MountedPath {
            ids: vec!["game".into()],
            mount: Mount::Directory(path),
        });
    }
    let mut assets = BTreeMap::new();
    if let Some(package) = &vmf.assets {
        assets.extend(
            package
                .entries()
                .iter()
                .map(|entry| (entry.name.clone(), entry.data.clone())),
        );
    }
    let mut bsp_source = None;
    if let Some(claim) = &sources.bsp {
        let bound = claim.destination();
        let path = bound.authored_path();
        let source = Source::capture(path, PakLimits::default().max_bsp_bytes as u64)
            .map_err(|e| e.to_string())?;
        bound
            .verify()
            .map_err(|error| format!("Companion BSP {}: {error}", path.display()))?;
        let bytes = source
            .clone()
            .read()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        bsp_source = Some(source);
        let bsp = Bsp::parse_bounded(&bytes, 256 * 1024 * 1024, 4096)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let archive = bsp
            .pak_data(PakLimits::default())
            .map_err(|e| format!("{} PAK: {e}", path.display()))?;
        let mut names = BTreeSet::new();
        for entry in archive.entries {
            let name = asset_path(&entry.name).map_err(|e| e.to_string())?;
            if !names.insert(name.clone()) {
                return Err(format!(
                    "Case-colliding companion BSP entry: {}",
                    entry.name
                ));
            }
            retain_asset(&mut assets, name, entry.data)?;
        }
    }
    let mut package = Package {
        game: game.clone(),
        base: base.clone(),
        roots: Arc::new(roots),
        captures: std::array::from_fn(|_| {
            compiler::asset_sources::BuildMaterialSources::portable()
        }),
        assets,
        base_paths: BTreeSet::new(),
        read_bytes: 0,
    };
    let imported = package.assets.keys().cloned().collect::<Vec<_>>();
    let mut c = Collection::new(Input::Package(&mut package), source, destination);
    c.prepare_level_sounds()?;
    c.surface_property("default", "map surface defaults")?;
    c.world(vmf)?;
    c.prepare_particles(vmf)?;
    for path in imported {
        c.enqueue(path, "imported package")?;
    }
    for solid in vmf.solids() {
        for side in &solid.sides {
            if let Some(message) = compiler::instances::unresolved_material(solid.id, side) {
                return Err(message);
            }
            c.brush_material(
                vmt::material_path(&side.material),
                format!("brush {} side {}", solid.id, side.id),
            )?;
        }
    }
    for entity in &vmf.entities {
        c.entity(entity, catalog, false, None)?;
    }
    while let Some(result) = c.next() {
        result?;
    }
    drop(c);
    let archive = PakArchive {
        entries: package
            .assets
            .into_iter()
            .map(|(name, data)| PakEntry { name, data })
            .collect(),
    };
    let base_paths = required_base(&package.base_paths).cloned().collect();
    let assets = match &vmf.assets {
        Some(previous) if previous.same_content(&archive, &base_paths) => previous.clone(),
        Some(previous) if previous.same_assets(&archive) => Arc::new(
            previous
                .with_base_dependencies(base_paths)
                .map_err(|e| e.to_string())?,
        ),
        _ => Arc::new(MapAssets::new(archive, base_paths).map_err(|error| error.to_string())?),
    };
    let games = [package.roots, package.game, package.base];
    let mut guards = Vec::new();
    for (capture, game) in package.captures.into_iter().zip(games) {
        guards.push((
            game.clone(),
            capture
                .source_guard(&game, &compiler::Control::default())
                .map_err(|e| e.to_string())?,
        ));
    }
    let prepared = Prepared {
        assets,
        guards,
        bsp: bsp_source,
    };
    prepared.verify()?;
    Ok(prepared)
}
