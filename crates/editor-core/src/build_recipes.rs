use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::sync::{Arc, Mutex, MutexGuard};

use crate::preference_file::{CoordinatedFile, ObservedSource, Source};
use crate::shared_lists;

pub(crate) const FILE_NAME: &str = "build-recipes.json";
pub(crate) const LOCK_FILE_NAME: &str = ".build-recipes.lock";
pub(crate) const VERSION: u32 = 1;
pub(crate) const MAX_RECIPES: usize = 32;
pub(crate) const MAX_NAME_BYTES: usize = 80;
pub(crate) const MAX_FILE_BYTES: usize = 65_536;
pub(crate) const MAX_ERROR_BYTES: usize = 512;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Identity {
    pub(crate) id: String,
    pub(crate) name: String,
}

use crate::build_settings::BuildSettings as Settings;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recipe {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) settings: Settings,
}

impl Recipe {
    pub(crate) fn identity(&self) -> Identity {
        Identity {
            id: self.id.clone(),
            name: self.name.clone(),
        }
    }

    pub(crate) fn json(&self, builtin: bool) -> Value {
        let description = self
            .settings
            .description()
            .expect("recipe settings are validated");
        json!({"id":self.id,"name":self.name,"builtin":builtin,"settings":self.settings.report(),"description":description})
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct File {
    pub(crate) version: u32,
    pub(crate) next_id: u64,
    pub(crate) recipes: Vec<Recipe>,
}

impl Default for File {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            recipes: Vec::new(),
        }
    }
}

struct Registry {
    file: File,
    revision: u64,
    path: Option<PathBuf>,
    disk: Option<ObservedSource>,
    load_failed: bool,
    error: Option<String>,
    /// Holds only until the saved file is as expected again.
    disk_error: Option<String>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            file: File::default(),
            revision: 1,
            path: None,
            disk: None,
            load_failed: false,
            error: None,
            disk_error: None,
        }
    }
}

pub(crate) fn builtins() -> [Recipe; 2] {
    [
        Recipe {
            id: "fast".into(),
            name: "Fast preview".into(),
            settings: compiler::Options::default().into(),
        },
        Recipe {
            id: "final".into(),
            name: "Final lighting".into(),
            settings: compiler::Options {
                lighting: compiler::LightingMode::DirectLdr,
                terrain_lighting_normals: compiler::TerrainLightingNormals::Authored,
                physics: compiler::PhysicsMode::Engine,
                postprocess_order: compiler::PostprocessOrder::LightingThenPhysics,
                sky_quality: compiler::SkyQuality::Detailed,
                visibility: compiler::VisibilityMode::Detailed,
                bounces: compiler::MAX_LIGHT_BOUNCES,
                styled_model_bounces: false,
                smoothing_angle: 45,
                lighting_work_limit: compiler::MAX_LIGHTING_WORK_LIMIT,
                generate_reflections: false,
                reflection_bounces: compiler::Options::default().reflection_bounces,
                radar_overview: compiler::radar::Mode::Off,
                pack_sky_assets: false,
                pack_water_assets: false,
                pack_static_prop_assets: false,
                bake_static_prop_vertices: false,
                reflect_static_props: false,
                brush_texture_shadows: false,
                colored_texture_shadows: false,
                refine_ambient_probes: false,
            }
            .into(),
        },
    ]
}

fn recipe_name(name: &str) -> Result<String, String> {
    crate::preference_file::named_preference(name, MAX_NAME_BYTES, "Recipe")
}

pub(crate) fn validate(file: &File) -> Result<(), String> {
    if file.version != VERSION || file.recipes.len() > MAX_RECIPES || file.next_id == 0 {
        return Err("Unsupported or oversized build recipe file".into());
    }
    let mut ids = HashSet::new();
    let mut names = builtins()
        .map(|recipe| recipe.name.to_lowercase())
        .into_iter()
        .collect::<HashSet<_>>();
    for recipe in &file.recipes {
        let id = recipe
            .id
            .strip_prefix("custom:")
            .and_then(|id| id.parse::<u64>().ok())
            .filter(|id| *id > 0 && *id < file.next_id)
            .ok_or("Invalid custom recipe identifier")?;
        if !ids.insert(id) || !names.insert(recipe.name.to_lowercase()) {
            return Err("Duplicate build recipe identifier or name".into());
        }
        if recipe_name(&recipe.name)? != recipe.name {
            return Err("Stored recipe name must not have surrounding whitespace".into());
        }
        recipe.settings.options()?;
    }
    Ok(())
}

fn target(path: &Path) -> Result<CoordinatedFile<'_, &OsStr>, String> {
    Ok(CoordinatedFile {
        directory: path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
        file_name: path
            .file_name()
            .ok_or("Build recipe storage must have a file name")?,
        lock_name: LOCK_FILE_NAME,
        label: "Build recipes",
        reload: "Reload recipes",
        saved_description: "saved recipes",
        max_bytes: MAX_FILE_BYTES as u64,
    })
}

fn load(path: &Path) -> Result<(File, ObservedSource), String> {
    let disk = target(path)?.observe_following()?;
    let file = match &disk.source {
        Source::File { bytes, length, .. } => {
            if *length > MAX_FILE_BYTES as u64 {
                return Err(format!("Build recipe file exceeds {MAX_FILE_BYTES} bytes"));
            }
            serde_json::from_slice(bytes).map_err(|error| error.to_string())?
        }
        Source::Missing => File::default(),
    };
    validate(&file)?;
    Ok((file, disk))
}

#[derive(Clone, Default)]
pub struct Authority {
    state: Arc<Mutex<Registry>>,
}

const NOT_LOADED: &str =
    "Build recipes did not load; fix storage and Reload recipes before editing custom recipes";
const NOT_READ: &str = "Reload recipes before writing saved recipes";

pub(crate) struct Edited {
    pub recipe: Recipe,
    pub snapshot: Snapshot,
    pub is_changed: bool,
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub file: File,
    pub revision: u64,
    pub path: Option<PathBuf>,
    pub load_failed: bool,
    pub error: Option<String>,
}

pub(crate) enum Edit<'a> {
    Save {
        name: &'a str,
        replace: Option<&'a str>,
        settings: Settings,
    },
    Rename {
        id: &'a str,
        name: &'a str,
    },
    Delete {
        id: &'a str,
    },
}

pub(crate) fn configured_path(directory: Result<PathBuf, String>) -> Result<PathBuf, String> {
    configured_path_with_override(directory, std::env::var_os("HAMMERR_BUILD_RECIPES"))
}

fn configured_path_with_override(
    directory: Result<PathBuf, String>,
    override_path: Option<OsString>,
) -> Result<PathBuf, String> {
    let path = match override_path {
        Some(path) if path.is_empty() => {
            return Err("HAMMERR_BUILD_RECIPES must be a file path".into());
        }
        Some(path) => PathBuf::from(path),
        None => directory?.join(FILE_NAME),
    };
    if path.to_str().is_none() {
        return Err("Build recipe storage path must be valid UTF-8; set HAMMERR_BUILD_RECIPES to a UTF-8 path and restart".into());
    }
    Ok(path)
}

impl Snapshot {
    pub fn find(&self, id: &str) -> Result<Recipe, String> {
        builtins()
            .into_iter()
            .chain(self.file.recipes.iter().cloned())
            .find(|recipe| recipe.id == id)
            .ok_or_else(|| "Build recipe no longer exists".into())
    }
    pub fn identity(
        &self,
        active: Option<&Identity>,
        options: compiler::Options,
    ) -> Option<Identity> {
        let active = active?;
        self.find(&active.id)
            .ok()
            .filter(|recipe| {
                recipe
                    .settings
                    .options()
                    .is_ok_and(|saved| saved == options)
            })
            .map(|recipe| recipe.identity())
    }
}

impl Authority {
    pub fn configured(directory: Result<PathBuf, String>) -> Self {
        let authority = Self::default();
        let _ = authority.configure_at(configured_path(directory));
        authority
    }
    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.state
            .lock()
            .expect("Build recipes authority was poisoned")
    }
    pub(crate) fn configure_at(&self, path: Result<PathBuf, String>) -> Result<(), String> {
        let mut state = self.lock();
        let loaded = path
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|path| load(path));
        state.path = path.ok();
        shared_lists::advance(&mut state.revision);
        match loaded {
            Ok((file, disk)) => {
                state.file = file;
                state.disk = Some(disk);
                state.load_failed = false;
                state.set_error(None);
                Ok(())
            }
            Err(error) => {
                state.load_failed = true;
                let error = format!("Build recipes could not load: {error}");
                state.set_error(Some(error.clone()));
                Err(error)
            }
        }
    }
    pub(crate) fn snapshot(&self) -> Snapshot {
        self.lock().snapshot()
    }
    pub(crate) fn revision(&self) -> u64 {
        self.lock().revision
    }
    pub(crate) fn find(
        &self,
        id: &str,
        expected: Option<u64>,
    ) -> Result<(Recipe, Snapshot), String> {
        let state = self.lock();
        state.check_revision(expected)?;
        let snapshot = state.snapshot();
        let recipe = snapshot.find(id)?;
        Ok((recipe, snapshot))
    }
    pub(crate) fn reload(&self, expected: Option<u64>) -> Result<Snapshot, String> {
        let mut state = self.lock();
        state.check_revision(expected)?;
        let path = state
            .path
            .as_deref()
            .ok_or("Build recipe storage is unavailable; session-only recipes remain editable")?;
        let loaded = load(path);
        let was_fine = !state.load_failed && state.error.is_none() && state.disk_error.is_none();
        match loaded {
            Ok((_, disk)) if was_fine && disk.has_same_content(state.disk.as_ref()) => {
                state.disk = Some(disk);
                Ok(state.snapshot())
            }
            Ok((file, disk)) => {
                shared_lists::advance(&mut state.revision);
                state.file = file;
                state.disk = Some(disk);
                state.load_failed = false;
                state.set_error(None);
                Ok(state.snapshot())
            }
            Err(error) => {
                shared_lists::advance(&mut state.revision);
                state.load_failed = true;
                let error = map_core::entity_helpers::bounded_preview(
                    &format!("Build recipes could not reload: {error}"),
                    MAX_ERROR_BYTES,
                );
                state.set_error(Some(error.clone()));
                Err(error)
            }
        }
    }
    pub(crate) fn edit(&self, expected: Option<u64>, edit: Edit<'_>) -> Result<Edited, String> {
        let mut state = self.lock();
        state.check_revision(expected)?;
        let mut file = state.file.clone();
        let recipe = match edit {
            Edit::Save {
                name,
                replace,
                settings,
            } => {
                let name = recipe_name(name)?;
                let id = match replace {
                    Some(id) => {
                        if !file.recipes.iter().any(|recipe| recipe.id == id) {
                            return Err(
                                "Choose an existing custom recipe; built-in recipes cannot change"
                                    .into(),
                            );
                        }
                        id.to_owned()
                    }
                    None => {
                        if file.recipes.len() == MAX_RECIPES {
                            return Err(format!("Keep at most {MAX_RECIPES} custom build recipes"));
                        }
                        let id = format!("custom:{}", file.next_id);
                        file.next_id = file
                            .next_id
                            .checked_add(1)
                            .ok_or("Build recipe identifiers exhausted")?;
                        id
                    }
                };
                let recipe = Recipe {
                    id: id.clone(),
                    name,
                    settings,
                };
                file.recipes.retain(|recipe| recipe.id != id);
                file.recipes.push(recipe.clone());
                recipe
            }
            Edit::Rename { id, name } => {
                let name = recipe_name(name)?;
                let recipe = file
                    .recipes
                    .iter_mut()
                    .find(|recipe| recipe.id == id)
                    .ok_or("Choose an existing custom recipe; built-in recipes cannot change")?;
                if recipe.name == name {
                    let recipe = recipe.clone();
                    state.check_disk()?;
                    return Ok(Edited {
                        recipe,
                        snapshot: state.snapshot(),
                        is_changed: false,
                    });
                }
                recipe.name = name;
                recipe.clone()
            }
            Edit::Delete { id } => {
                let index = file
                    .recipes
                    .iter()
                    .position(|recipe| recipe.id == id)
                    .ok_or(
                        "Choose an existing custom recipe; built-in recipes cannot be deleted",
                    )?;
                file.recipes.remove(index)
            }
        };
        state.publish(file)?;
        Ok(Edited {
            recipe,
            snapshot: state.snapshot(),
            is_changed: true,
        })
    }
}

impl Registry {
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            file: self.file.clone(),
            revision: self.revision,
            path: self.path.clone(),
            load_failed: self.load_failed,
            error: self.disk_error.as_ref().or(self.error.as_ref()).cloned(),
        }
    }
    fn check_revision(&self, expected: Option<u64>) -> Result<(), String> {
        if expected.is_some_and(|revision| revision != self.revision) {
            return Err(
                "Build recipes changed; reload the list before applying this action".into(),
            );
        }
        Ok(())
    }
    fn set_error(&mut self, error: Option<String>) {
        self.error = error;
        self.disk_error = None;
    }
    fn check_disk(&mut self) -> Result<(), String> {
        let compared = self.compare_with_disk();
        let checked = compared.map_err(|error| format!("Build recipes could not save: {error}"));
        self.disk_error = checked.as_ref().err().cloned();
        checked
    }
    fn compare_with_disk(&self) -> Result<(), String> {
        if self.load_failed {
            return Err(NOT_LOADED.into());
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        let expected = self.disk.as_ref().ok_or(NOT_READ)?;
        let current = target(path)?
            .observe_following_from(expected)
            .map_err(|error| {
                format!(
                    "Reload recipes before editing; the saved file could not be checked: {error}"
                )
            })?;
        if !current.has_same_content(Some(expected)) {
            return Err("Build recipes changed on disk; Reload recipes before editing".into());
        }
        Ok(())
    }
    fn publish(&mut self, file: File) -> Result<(), String> {
        validate(&file)?;
        let state = self;
        let mut write_committed = false;
        let result: Result<(), String> = (|| {
            if state.load_failed {
                return Err(NOT_LOADED.into());
            }
            let bytes = serde_json::to_vec_pretty(&file).map_err(|error| error.to_string())?;
            if bytes.len() > MAX_FILE_BYTES {
                return Err("Build recipes exceed the storage limit".into());
            }
            if let Some(path) = &state.path {
                let expected = state.disk.as_ref().ok_or(NOT_READ)?;
                let publication = target(path)?.publish_following(&bytes, expected).map_err(
                    |error| {
                        if error.conflict {
                            format!(
                                "Build recipes changed on disk; Reload recipes before editing: {}",
                                error.message
                            )
                        } else {
                            error.message
                        }
                    },
                )?;
                write_committed = true;
                match publication.source {
                    Ok(source) => state.disk = Some(source),
                    Err(error) => {
                        state.load_failed = true;
                        return Err(format!(
                            "The recipe file was written but verification failed; Reload recipes before editing: {error}"
                        ));
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            let error = if write_committed {
                error
            } else {
                format!("Build recipes could not save: {error}")
            };
            state.set_error(Some(error.clone()));
            return Err(error);
        }
        state.file = file;
        shared_lists::advance(&mut state.revision);
        state.set_error(None);
        Ok(())
    }
}
