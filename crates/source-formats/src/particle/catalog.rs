use crate::{
    gamefs::GameFs,
    particle,
    vmf::{Entity, Vmf},
};
use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

pub use super::map_manifest_path;

pub const GLOBAL_MANIFEST: &str = "particles/particles_manifest.txt";
const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_SYSTEMS: usize = 16384;
const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Entry {
    pub definition: particle::Definition,
    pub source: String,
    pub manifest: Arc<str>,
    pub precache: bool,
    pub encoded_bytes: usize,
    pub elements: usize,
    pub fingerprint: u64,
}

pub struct Catalog {
    pub entries: Vec<Entry>,
    private: BTreeMap<[u8; 16], Entry>,
    aliases: BTreeMap<String, usize>,
    pub ambiguous: BTreeSet<String>,
    pub files: usize,
    pub map_manifest: Option<Arc<str>>,
}

pub enum LookupError {
    Ambiguous,
    Missing,
}

impl LookupError {
    pub fn preview_message(self) -> &'static str {
        match self {
            Self::Ambiguous => "Particle system name matches more than one mounted definition",
            Self::Missing => "Particle system is outside the active manifest",
        }
    }
}

impl Catalog {
    pub fn unique_entry(&self, key: &str) -> Result<&Entry, LookupError> {
        if self.ambiguous.contains(key) {
            return Err(LookupError::Ambiguous);
        }
        self.aliases
            .get(key)
            .map(|&index| &self.entries[index])
            .ok_or(LookupError::Missing)
    }

    pub fn precached(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .chain(self.private.values())
            .filter(|entry| entry.definition.root && entry.precache)
    }

    pub fn child(&self, child: &particle::ChildReference) -> Result<&Entry, LookupError> {
        match child.private_id {
            Some(id) => self.private.get(&id).ok_or(LookupError::Missing),
            None => self.unique_entry(&child.name.to_ascii_lowercase()),
        }
    }
}

pub fn read(game: &GameFs, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    game.read_limited(path, limit)
        .map_err(|error| format!("{path}: {error}"))?
        .ok_or_else(|| format!("{path} is missing from the content mounts"))
}

pub fn fingerprint(data: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

pub fn is_particle_entity(entity: &Entity) -> bool {
    entity
        .classname()
        .is_some_and(|class| class.eq_ignore_ascii_case("info_particle_system"))
}

pub fn validate_particle_entity(entity: &Entity) -> Result<(), String> {
    if !entity.solids.is_empty() || !is_particle_entity(entity) {
        return Err("Choose an info_particle_system point entity".into());
    }
    if ["classname", "effect_name"]
        .iter()
        .any(|key| entity.properties.get_all(key).take(2).count() > 1)
    {
        return Err("Repair duplicate classname or effect_name fields first".into());
    }
    Ok(())
}

pub fn packed_manifest(vmf: &Vmf) -> bool {
    vmf.assets.as_ref().is_some_and(|assets| {
        assets
            .entries()
            .iter()
            .any(|entry| entry.name == particle::PACKED_MANIFEST)
    })
}

pub fn load(game: &GameFs, map_manifest: Option<&str>) -> Result<Catalog, String> {
    let manifest = match map_manifest {
        Some(path @ particle::PACKED_MANIFEST) => {
            Some((path.into(), read(game, path, particle::MAX_MANIFEST_BYTES)?))
        }
        Some(path) => game
            .read_limited(path, particle::MAX_MANIFEST_BYTES)
            .map_err(|error| format!("{path}: {error}"))?
            .map(|bytes| (path.to_owned(), bytes)),
        None => None,
    };
    load_with_reader(manifest, |path, limit| read(game, path, limit))
}

pub fn load_with_reader(
    map_manifest: Option<(String, Vec<u8>)>,
    mut read: impl FnMut(&str, usize) -> Result<Vec<u8>, String>,
) -> Result<Catalog, String> {
    let global = read(GLOBAL_MANIFEST, particle::MAX_MANIFEST_BYTES)?;
    let mut files =
        particle::manifest(&global).map_err(|error| format!("{GLOBAL_MANIFEST}: {error}"))?;
    let mut map_files = Vec::new();
    let mut active_map_manifest = None;
    if let Some((path, data)) = map_manifest {
        map_files = particle::map_manifest(&data).map_err(|error| format!("{path}: {error}"))?;
        active_map_manifest = Some(Arc::<str>::from(path));
        let paths = map_files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<BTreeSet<_>>();
        files.retain(|file| !paths.contains(file.path.as_str()));
    }
    let mut catalog = Catalog {
        entries: Vec::new(),
        private: BTreeMap::new(),
        aliases: BTreeMap::new(),
        ambiguous: BTreeSet::new(),
        files: files.len() + map_files.len(),
        map_manifest: active_map_manifest.clone(),
    };
    let global_manifest = Arc::<str>::from(GLOBAL_MANIFEST);
    let mut total = 0usize;
    let mut metadata_bytes = 0usize;
    let map_source = active_map_manifest.as_ref().unwrap_or(&global_manifest);
    for (file, manifest) in files
        .into_iter()
        .map(|file| (file, &global_manifest))
        .chain(map_files.into_iter().map(|file| (file, map_source)))
    {
        let data = read(
            &file.path,
            particle::MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total),
        )?;
        total += data.len();
        let parsed = particle::parse(&data).map_err(|error| format!("{}: {error}", file.path))?;
        let fingerprint = fingerprint(&data);
        for definition in parsed.definitions {
            if catalog.entries.len() + catalog.private.len() == MAX_SYSTEMS {
                return Err("Particle catalog exceeds 16,384 systems".into());
            }
            metadata_bytes += definition.name.len()
                + file.path.len()
                + definition.material.as_ref().map_or(0, String::len)
                + definition.cull_replacement.as_ref().map_or(0, String::len)
                + definition
                    .functions
                    .values()
                    .flatten()
                    .map(String::len)
                    .sum::<usize>()
                + definition
                    .children
                    .iter()
                    .map(|child| size_of_val(child) + child.name.len())
                    .sum::<usize>();
            if metadata_bytes > MAX_METADATA_BYTES {
                return Err("Particle catalog metadata exceeds 16 MiB".into());
            }
            let entry = Entry {
                definition,
                source: file.path.clone(),
                manifest: manifest.clone(),
                precache: file.precache || !Arc::ptr_eq(manifest, &global_manifest),
                encoded_bytes: data.len(),
                elements: parsed.elements,
                fingerprint,
            };
            if let Some(id) = entry.definition.private_id {
                if catalog.private.insert(id, entry).is_some() {
                    return Err(format!(
                        "{}: duplicate private particle system ID",
                        file.path
                    ));
                }
            } else {
                catalog.entries.push(entry);
            }
        }
    }
    if let Some(manifest) = &active_map_manifest {
        let map_names = catalog
            .entries
            .iter()
            .filter(|entry| Arc::ptr_eq(&entry.manifest, manifest))
            .map(|entry| entry.definition.name.to_ascii_lowercase())
            .collect::<BTreeSet<_>>();
        catalog.entries.retain(|entry| {
            Arc::ptr_eq(&entry.manifest, manifest)
                || !map_names.contains(&entry.definition.name.to_ascii_lowercase())
        });
    }
    catalog.entries.sort_by_cached_key(|entry| {
        (
            entry.definition.name.to_ascii_lowercase(),
            entry.source.clone(),
        )
    });
    for (index, entry) in catalog.entries.iter().enumerate() {
        let key = entry.definition.name.to_ascii_lowercase();
        if catalog.aliases.insert(key.clone(), index).is_some() {
            catalog.ambiguous.insert(key);
        }
    }
    Ok(catalog)
}
