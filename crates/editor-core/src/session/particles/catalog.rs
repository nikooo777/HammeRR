use source_formats::{gamefs::GameFs, particle};
use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_SYSTEMS: usize = 16384;
const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Entry {
    pub definition: particle::Definition,
    pub source: String,
    pub precache: bool,
    pub encoded_bytes: usize,
    pub elements: usize,
    pub fingerprint: u64,
}

pub(super) struct Catalog {
    pub entries: Vec<Entry>,
    aliases: BTreeMap<String, usize>,
    pub ambiguous: BTreeSet<String>,
    pub files: usize,
}

pub(super) enum LookupError {
    Ambiguous,
    Missing,
}

impl LookupError {
    pub(super) fn preview_message(self) -> &'static str {
        match self {
            Self::Ambiguous => "Particle system name matches more than one mounted definition",
            Self::Missing => "Particle system is outside the active manifest",
        }
    }
}

impl Catalog {
    pub(super) fn unique_entry(&self, key: &str) -> Result<&Entry, LookupError> {
        if self.ambiguous.contains(key) {
            return Err(LookupError::Ambiguous);
        }
        self.aliases
            .get(key)
            .map(|&index| &self.entries[index])
            .ok_or(LookupError::Missing)
    }
}

pub(super) fn read(game: &GameFs, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    game.read_limited(path, limit)
        .map_err(|error| format!("{path}: {error}"))?
        .ok_or_else(|| format!("{path} is missing from the content mounts"))
}

pub(super) fn fingerprint(data: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn load(game: &GameFs) -> Result<Catalog, String> {
    let manifest = read(
        game,
        "particles/particles_manifest.txt",
        particle::MAX_MANIFEST_BYTES,
    )?;
    let files =
        particle::manifest(&manifest).map_err(|error| format!("Particle manifest: {error}"))?;
    let mut catalog = Catalog {
        entries: Vec::new(),
        aliases: BTreeMap::new(),
        ambiguous: BTreeSet::new(),
        files: files.len(),
    };
    let mut total = 0usize;
    let mut metadata_bytes = 0usize;
    for file in files {
        let data = read(
            game,
            &file.path,
            particle::MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total),
        )?;
        total += data.len();
        let parsed = particle::parse(&data).map_err(|error| format!("{}: {error}", file.path))?;
        if catalog.entries.len() + parsed.definitions.len() > MAX_SYSTEMS {
            return Err("Particle catalog exceeds 16,384 named systems".into());
        }
        let fingerprint = fingerprint(&data);
        for definition in parsed.definitions {
            metadata_bytes += definition.name.len()
                + file.path.len()
                + definition.material.as_ref().map_or(0, String::len)
                + definition
                    .functions
                    .values()
                    .flatten()
                    .map(String::len)
                    .sum::<usize>()
                + definition.children.iter().map(String::len).sum::<usize>();
            if metadata_bytes > MAX_METADATA_BYTES {
                return Err("Particle catalog metadata exceeds 16 MiB".into());
            }
            catalog.entries.push(Entry {
                definition,
                source: file.path.clone(),
                precache: file.precache,
                encoded_bytes: data.len(),
                elements: parsed.elements,
                fingerprint,
            });
        }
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
