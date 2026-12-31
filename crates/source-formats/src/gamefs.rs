//! The engine's layered game filesystem, configured from `gameinfo.txt`.
//!
//! Files are looked up by game path (`materials/tools/toolsnodraw.vmt`)
//! through an ordered list of mounts; the first mount that has the file wins.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::keyvalues::{self, Node};
use crate::vmf::portable::MapAssets;
use crate::vpk::Vpk;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: {source}")]
    Syntax {
        path: PathBuf,
        source: keyvalues::ParseError,
    },
    #[error("{0}: no GameInfo/FileSystem/SearchPaths block")]
    NoSearchPaths(PathBuf),
}

/// Lowercase, forward slashes, no leading `/` or `./`.
pub fn normalize(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&part.to_ascii_lowercase());
    }
    out
}

pub fn asset_relative(path: &str) -> io::Result<String> {
    if path.starts_with(['/', '\\'])
        || path.contains([':', '\0'])
        || path.split(['/', '\\']).any(|part| part == "..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "asset paths must be relative to a content mount and cannot contain '..'",
        ));
    }
    Ok(normalize(path))
}

#[derive(Debug, Clone)]
pub enum Mount {
    Directory(PathBuf),
    Pak(Vpk),
}

impl Mount {
    fn identity(&self) -> Result<(PathBuf, Option<PathBuf>), Error> {
        let canonical = |path: &Path| {
            fs::canonicalize(path).map_err(|source| Error::Io {
                path: path.into(),
                source,
            })
        };
        let namespace = match self {
            Self::Directory(_) => None,
            Self::Pak(vpk) => {
                let archive = vpk.archive_path(0);
                Some(
                    canonical(&archive.with_file_name("."))?
                        .join(archive.file_name().expect("Archive path has a filename")),
                )
            }
        };
        Ok((canonical(self.location())?, namespace))
    }

    pub fn location(&self) -> &Path {
        match self {
            Self::Directory(root) => root,
            Self::Pak(vpk) => vpk.path(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetOrigin {
    Directory { mount: PathBuf, file: PathBuf },
    Vpk { index: PathBuf, files: Vec<PathBuf> },
}

#[derive(Debug)]
pub struct MountedAsset {
    pub data: Vec<u8>,
    pub origin: AssetOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AssetStamp {
    pub(crate) length: u64,
    modified: Option<SystemTime>,
    #[cfg(not(unix))]
    created: Option<SystemTime>,
    #[cfg(unix)]
    unix: (u64, u64, i64, i64),
}

impl From<&fs::Metadata> for AssetStamp {
    fn from(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            length: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
            #[cfg(unix)]
            unix: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        }
    }
}

#[derive(Debug)]
struct CachedAsset {
    stamp: AssetStamp,
    crc: u32,
}

impl CachedAsset {
    fn current(&self, path: &Path) -> io::Result<bool> {
        Ok(
            existing(path, fs::symlink_metadata(path))?.is_some_and(|metadata| {
                metadata.is_file() && AssetStamp::from(&metadata) == self.stamp
            }),
        )
    }
}

#[derive(Debug)]
struct MapCache {
    directory: tempfile::TempDir,
    digest: String,
    files: BTreeMap<String, CachedAsset>,
}

fn cache_changed(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "Portable map cache changed at {}. Reload content to restore it.",
            path.display()
        ),
    )
}

impl MapCache {
    fn extract(assets: &MapAssets, cache: &Path) -> io::Result<Self> {
        fs::create_dir_all(cache)?;
        let directory = tempfile::Builder::new()
            .prefix("vmf-assets-")
            .tempdir_in(cache)?;
        let mut files = BTreeMap::new();
        for entry in assets.entries() {
            let path = directory.path().join(&entry.name);
            fs::create_dir_all(
                path.parent()
                    .ok_or_else(|| io::Error::other("Asset has no parent"))?,
            )?;
            let mut file = fs::File::create_new(&path)?;
            file.write_all(&entry.data)?;
            drop(file);
            let metadata = fs::symlink_metadata(&path)?;
            files.insert(
                entry.name.clone(),
                CachedAsset {
                    stamp: AssetStamp::from(&metadata),
                    crc: crc32fast::hash(&entry.data),
                },
            );
        }
        Ok(Self {
            directory,
            digest: assets.digest().into(),
            files,
        })
    }

    fn current(&self) -> io::Result<bool> {
        for (name, cached) in &self.files {
            if !cached.current(&self.directory.path().join(name))? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

struct DirectoryAsset {
    path: PathBuf,
    size: u64,
    expected_crc: Option<u32>,
}

impl DirectoryAsset {
    fn read(&self, maximum: usize) -> io::Result<Vec<u8>> {
        let file = fs::File::open(&self.path)?;
        let size = file.metadata()?.len();
        let maximum = if self.expected_crc.is_some() {
            maximum.min(self.size as usize)
        } else {
            maximum
        };
        check_file_size(size, maximum)?;
        let mut data = Vec::new();
        data.try_reserve_exact(size as usize)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        file.take(maximum.saturating_add(1) as u64)
            .read_to_end(&mut data)?;
        if data.len() > maximum {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "asset grew beyond its byte read limit",
            ));
        }
        if let Some(crc) = self.expected_crc
            && (data.len() as u64 != self.size || crc32fast::hash(&data) != crc)
        {
            return Err(cache_changed(&self.path));
        }
        Ok(data)
    }
}

fn check_file_size(size: u64, maximum: usize) -> io::Result<()> {
    if size > maximum as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "asset exceeds the caller's byte read limit",
        ));
    }
    Ok(())
}

fn existing<T>(path: &Path, result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{}: {error}", path.display()),
        )),
    }
}

fn entry_metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    let Some(metadata) = existing(path, fs::symlink_metadata(path))? else {
        return Ok(None);
    };
    if metadata.file_type().is_symlink() {
        fs::metadata(path).map(Some)
    } else {
        Ok(Some(metadata))
    }
}

fn search_path_key(path: &Path) -> Vec<u8> {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .map(u8::to_ascii_lowercase)
        .collect()
}

fn unique_case_match(directory: &Path, component: &str) -> io::Result<Option<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut matched = None;
    for entry in entries {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(component))
        {
            if matched.is_some() {
                return Err(io::Error::other(format!(
                    "Case-colliding asset identity in {}: {component}",
                    directory.display()
                )));
            }
            matched = Some(entry.path());
        }
    }
    Ok(matched)
}

fn canonical_entry(path: &Path) -> io::Result<Option<PathBuf>> {
    let canonical = existing(path, path.canonicalize())?;
    if canonical.is_none()
        && existing(path, path.symlink_metadata())?.is_some_and(|entry| entry.is_symlink())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: dangling symlink", path.display()),
        ));
    }
    Ok(canonical)
}

fn check_mount(path: &Path, canonical: &Path, boundary: &Path) -> io::Result<()> {
    if !canonical.starts_with(boundary) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: asset resolves outside its content mount",
                path.display()
            ),
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum CaseMatch {
    ExactFirst,
    Unique,
}

fn find_case_insensitive(
    root: &Path,
    relative: &str,
    mode: CaseMatch,
    mut trace: Option<&mut SourceTrace>,
) -> io::Result<Option<PathBuf>> {
    if let Some(trace) = trace.as_deref_mut() {
        trace.directory(root)?;
    }
    let Some(boundary) = canonical_entry(root)? else {
        return Ok(None);
    };
    let exact = root.join(relative);
    if let Some(trace) = trace.as_deref_mut() {
        trace.symlinks(&exact, 0)?;
    }
    if mode == CaseMatch::ExactFirst
        && let Some(canonical) = existing(&exact, exact.canonicalize())?
    {
        check_mount(&exact, &canonical, &boundary)?;
        if let Some(trace) = trace.as_deref_mut() {
            let mut parent = root.to_path_buf();
            for part in relative.split('/').filter(|part| !part.is_empty()) {
                trace.directory(&parent)?;
                parent.push(part);
            }
        }
        return Ok(Some(exact));
    }
    let mut current = root.to_path_buf();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        if let Some(trace) = trace.as_deref_mut() {
            trace.directory(&current)?;
        }
        let exact = current.join(part);
        current = if mode == CaseMatch::ExactFirst
            && existing(&exact, exact.symlink_metadata())?.is_some()
        {
            exact
        } else {
            let Some(matched) = unique_case_match(&current, part)? else {
                return Ok(None);
            };
            matched
        };
        if let Some(trace) = trace.as_deref_mut() {
            trace.symlinks(&current, 0)?;
        }
        let Some(canonical) = canonical_entry(&current)? else {
            return Ok(None);
        };
        check_mount(&current, &canonical, &boundary)?;
    }
    Ok(Some(current))
}

/// Physical sources and lookup dependencies for one asset in the mounted search paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetSourcePaths {
    /// Backing files, lookup targets and aliases, including higher-priority VPK indexes.
    pub files: Vec<PathBuf>,
    pub lookup_directories: Vec<PathBuf>,
    pub lookup_symlinks: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceTraceLimits {
    pub rows: usize,
    pub bytes: usize,
    pub path_bytes: usize,
}

#[derive(Default)]
struct SourceTrace {
    paths: AssetSourcePaths,
    limits: Option<SourceTraceLimits>,
    rows: usize,
    bytes: usize,
}

enum SourcePathKind {
    File,
    Directory,
    Symlink,
}

impl SourceTrace {
    fn new(limits: Option<SourceTraceLimits>) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }

    fn check_path(&self, path: &Path) -> io::Result<()> {
        if self
            .limits
            .is_some_and(|limits| path.as_os_str().as_encoded_bytes().len() > limits.path_bytes)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Asset source trace path exceeds its byte budget",
            ));
        }
        Ok(())
    }

    fn push(&mut self, path: PathBuf, kind: SourcePathKind) -> io::Result<()> {
        self.check_path(&path)?;
        let paths = match kind {
            SourcePathKind::File => &mut self.paths.files,
            SourcePathKind::Directory => &mut self.paths.lookup_directories,
            SourcePathKind::Symlink => &mut self.paths.lookup_symlinks,
        };
        if let Some(limits) = self.limits {
            if paths.contains(&path) {
                return Ok(());
            }
            let bytes = path
                .capacity()
                .checked_add(std::mem::size_of::<PathBuf>() + 64)
                .and_then(|bytes| self.bytes.checked_add(bytes))
                .filter(|bytes| *bytes <= limits.bytes)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Asset source trace exceeds its metadata byte budget",
                    )
                })?;
            if self.rows >= limits.rows {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Asset source trace exceeds its row budget",
                ));
            }
            self.rows += 1;
            self.bytes = bytes;
        }
        paths.push(path);
        Ok(())
    }

    fn file(&mut self, path: &Path) -> io::Result<()> {
        self.symlinks(path, 0)?;
        if let Some(parent) = path.parent() {
            self.directory(parent)?;
        }
        self.push(std::path::absolute(path)?, SourcePathKind::File)?;
        self.push(path.canonicalize()?, SourcePathKind::File)?;
        Ok(())
    }

    fn directory(&mut self, path: &Path) -> io::Result<()> {
        self.check_path(path)?;
        self.symlinks(path, 0)?;
        if existing(path, fs::metadata(path))?.is_some_and(|metadata| metadata.is_dir()) {
            self.push(std::path::absolute(path)?, SourcePathKind::Directory)?;
            self.push(path.canonicalize()?, SourcePathKind::Directory)?;
        }
        Ok(())
    }

    fn symlinks(&mut self, path: &Path, depth: usize) -> io::Result<()> {
        self.check_path(path)?;
        if depth > 40 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Asset provenance exceeds the symlink depth limit",
            ));
        }
        let mut current = PathBuf::new();
        for component in std::path::absolute(path)?.components() {
            current.push(component);
            self.check_path(&current)?;
            if matches!(component, std::path::Component::Prefix(_)) {
                continue;
            }
            let Some(metadata) = existing(&current, fs::symlink_metadata(&current))? else {
                if let Some(parent) = current.parent() {
                    self.push(parent.to_path_buf(), SourcePathKind::Directory)?;
                    self.push(parent.canonicalize()?, SourcePathKind::Directory)?;
                }
                return Ok(());
            };
            if metadata.file_type().is_symlink() {
                if !self.paths.lookup_symlinks.contains(&current) {
                    self.push(current.clone(), SourcePathKind::Symlink)?;
                    let target = fs::read_link(&current)?;
                    let target = if target.is_absolute() {
                        target
                    } else {
                        current.parent().unwrap_or(Path::new("/")).join(target)
                    };
                    self.symlinks(&target, depth + 1)?;
                }
                let Some(canonical) = existing(&current, current.canonicalize())? else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Asset provenance encountered a dangling symlink",
                    ));
                };
                let metadata = fs::metadata(&canonical)?;
                if metadata.is_file() {
                    self.push(canonical, SourcePathKind::File)?;
                } else if metadata.is_dir() {
                    self.push(canonical, SourcePathKind::Directory)?;
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Asset provenance requires regular file or directory symlink targets",
                    ));
                }
            }
        }
        Ok(())
    }

    fn finish(&mut self) {
        for paths in [
            &mut self.paths.files,
            &mut self.paths.lookup_directories,
            &mut self.paths.lookup_symlinks,
        ] {
            paths.sort();
            paths.dedup();
        }
    }
}

#[derive(Debug, Clone)]
pub struct MountedPath {
    /// Search path IDs such as `game`, `mod`, `platform`, lowercase.
    pub ids: Vec<String>,
    pub mount: Mount,
}

#[derive(Debug, Default)]
pub struct GameFs {
    map_cache: Option<MapCache>,
    /// The folder containing `gameinfo.txt` (e.g. `.../cstrike`).
    pub game_dir: PathBuf,
    /// The install root that relative search paths start from.
    pub base_dir: PathBuf,
    pub mounts: Vec<MountedPath>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchPathDependencies {
    pub wildcard_directories: Vec<PathBuf>,
    pub literal_mounts: Vec<PathBuf>,
}

struct SearchPath {
    ids: Vec<String>,
    path: PathBuf,
    wildcard: bool,
}

impl GameFs {
    fn cache_at(&self, root: &Path) -> Option<&MapCache> {
        self.map_cache
            .as_ref()
            .filter(|cache| cache.directory.path() == root)
    }

    fn directory_asset(
        &self,
        root: &Path,
        relative: &str,
        trace: Option<&mut SourceTrace>,
    ) -> io::Result<Option<DirectoryAsset>> {
        let cached = if let Some(cache) = self.cache_at(root) {
            let Some(file) = cache.files.get(relative) else {
                return Ok(None);
            };
            Some(file)
        } else {
            None
        };
        let Some(path) = find_case_insensitive(root, relative, CaseMatch::ExactFirst, trace)?
        else {
            return if cached.is_some() {
                Err(cache_changed(&root.join(relative)))
            } else {
                Ok(None)
            };
        };
        let size = if let Some(file) = cached {
            if !file.current(&path)? {
                return Err(cache_changed(&path));
            }
            file.stamp.length
        } else {
            let metadata = fs::metadata(&path)?;
            if !metadata.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{}: expected a regular asset file", path.display()),
                ));
            }
            metadata.len()
        };
        Ok(Some(DirectoryAsset {
            path,
            size,
            expected_crc: cached.map(|file| file.crc),
        }))
    }

    pub fn validate_case_identity(&self, path: &str) -> io::Result<()> {
        let relative = asset_relative(path)?;
        for mounted in self
            .mounts
            .iter()
            .filter(|mount| mount.ids.iter().any(|id| id == "game"))
        {
            let found = match &mounted.mount {
                Mount::Pak(pak) => pak.has_entry(&relative),
                Mount::Directory(root) => match self.cache_at(root) {
                    Some(cache) => cache.files.contains_key(&relative),
                    None => {
                        find_case_insensitive(root, &relative, CaseMatch::Unique, None)?.is_some()
                    }
                },
            };
            if found {
                break;
            }
        }
        Ok(())
    }

    pub fn map_assets_digest(&self) -> Option<&str> {
        self.map_cache.as_ref().map(|cache| cache.digest.as_str())
    }

    pub fn css_base_game(&self) -> Result<Self, String> {
        let archives = self.css_archives();
        if archives.mounts.is_empty() {
            return Err("No official base-game VPKs are mounted; portable sharing cannot distinguish custom assets".into());
        }
        Ok(archives)
    }

    pub fn css_archives(&self) -> Self {
        let directories = [
            self.base_dir.join("cstrike"),
            self.base_dir.join("hl2"),
            self.base_dir.join("platform"),
        ];
        let mounts: Vec<_> = self
            .mounts
            .iter()
            .filter(|mounted| match &mounted.mount {
                Mount::Directory(_) => false,
                Mount::Pak(pak) => {
                    pak.path().parent().is_some_and(|parent| {
                        directories.iter().any(|directory| directory == parent)
                    }) && pak
                        .path()
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            [
                                "cstrike_pak",
                                "cstrike_english",
                                "hl2_textures",
                                "hl2_misc",
                                "hl2_sound_misc",
                                "hl2_sound_vo_english",
                                "platform_misc",
                            ]
                            .iter()
                            .any(|stem| {
                                name == format!("{stem}.vpk") || name == format!("{stem}_dir.vpk")
                            })
                        })
                }
            })
            .cloned()
            .collect();
        Self {
            game_dir: self.game_dir.clone(),
            base_dir: self.base_dir.clone(),
            mounts,
            ..Self::default()
        }
    }

    pub fn prepare_map_assets(
        self: &Arc<Self>,
        assets: Option<&MapAssets>,
        cache_directory: impl FnOnce() -> Result<PathBuf, String>,
    ) -> Result<Arc<Self>, String> {
        let reuse = match (&self.map_cache, assets) {
            (None, None) => true,
            (Some(cache), Some(assets)) if cache.digest == assets.digest() => cache
                .current()
                .map_err(|e| format!("Cannot check portable map assets: {e}"))?,
            _ => false,
        };
        let mounted = if reuse {
            self.clone()
        } else {
            let cache = if assets.is_some() {
                cache_directory()?
            } else {
                PathBuf::new()
            };
            Arc::new(
                self.with_map_assets(assets, &cache)
                    .map_err(|e| format!("Cannot mount portable map assets: {e}"))?,
            )
        };
        if let Some(assets) = assets {
            for path in crate::vmf::portable::required_base(assets.base_dependencies()) {
                if !mounted
                    .contains(path)
                    .map_err(|e| format!("Base content {path}: {e}"))?
                {
                    return Err(format!(
                        "Portable map requires unavailable base content: {path}; mount the required game/content profile"
                    ));
                }
            }
        }
        Ok(mounted)
    }

    pub fn with_map_assets(&self, assets: Option<&MapAssets>, cache: &Path) -> io::Result<Self> {
        let mut result = Self {
            game_dir: self.game_dir.clone(),
            base_dir: self.base_dir.clone(),
            ..Self::default()
        };
        if let Some(assets) = assets {
            let map_cache = MapCache::extract(assets, cache)?;
            result.mounts.push(MountedPath {
                ids: vec!["game".into(), "mod".into()],
                mount: Mount::Directory(map_cache.directory.path().to_owned()),
            });
            result.map_cache = Some(map_cache);
        }
        for mounted in &self.mounts {
            if self.cache_at(mounted.mount.location()).is_some() {
                continue;
            }
            if let Mount::Pak(pak) = &mounted.mount {
                pak.verify_index()?;
            }
            result.mounts.push(mounted.clone());
        }
        Ok(result)
    }

    pub fn from_gameinfo(gameinfo: impl AsRef<Path>) -> Result<Self, Error> {
        let gameinfo = gameinfo.as_ref();
        let io_err = |path: &Path| {
            let path = path.to_path_buf();
            move |source| Error::Io { path, source }
        };
        let gameinfo = std::path::absolute(gameinfo).map_err(io_err(gameinfo))?;
        let gameinfo = gameinfo.as_path();
        let text = fs::read_to_string(gameinfo).map_err(io_err(gameinfo))?;
        let game_dir = gameinfo
            .parent()
            .expect("gameinfo names a file")
            .to_path_buf();
        let base_dir = game_dir.parent().unwrap_or(&game_dir).to_path_buf();
        let mut gamefs = Self {
            game_dir,
            base_dir,
            mounts: Vec::new(),
            map_cache: None,
        };
        for path in gamefs.resolved_search_paths(gameinfo, &text)? {
            gamefs.mount_search_path(path)?;
        }
        Ok(gamefs)
    }

    fn resolved_search_paths(&self, gameinfo: &Path, text: &str) -> Result<Vec<SearchPath>, Error> {
        let nodes = keyvalues::parse_lenient(text).map_err(|source| Error::Syntax {
            path: gameinfo.to_owned(),
            source,
        })?;
        let paths = find_block(&nodes, &["GameInfo", "FileSystem", "SearchPaths"])
            .ok_or_else(|| Error::NoSearchPaths(gameinfo.to_owned()))?;
        Ok(paths
            .iter()
            .filter_map(|node| {
                let value = node.as_str()?;
                let wildcard = value
                    .strip_suffix("/*")
                    .or_else(|| value.strip_suffix("\\*"));
                Some(SearchPath {
                    ids: node
                        .key
                        .split('+')
                        .map(|id| id.trim().to_ascii_lowercase())
                        .collect(),
                    path: self.resolve(wildcard.unwrap_or(value)),
                    wildcard: wildcard.is_some(),
                })
            })
            .collect())
    }

    pub fn search_path_dependencies(
        &self,
        gameinfo: &Path,
        text: &str,
    ) -> Result<SearchPathDependencies, Error> {
        let mut dependencies = SearchPathDependencies::default();
        for path in self.resolved_search_paths(gameinfo, text)? {
            if path.wildcard {
                dependencies.wildcard_directories.push(path.path);
            } else {
                if path
                    .path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("vpk"))
                {
                    dependencies
                        .literal_mounts
                        .extend(Vpk::index_candidates(&path.path));
                }
                dependencies.literal_mounts.push(path.path);
            }
        }
        dependencies.wildcard_directories.sort();
        dependencies.wildcard_directories.dedup();
        dependencies.literal_mounts.sort();
        dependencies.literal_mounts.dedup();
        Ok(dependencies)
    }

    fn resolve(&self, value: &str) -> PathBuf {
        let absolute = PathBuf::from(value.replace('\\', "/"));
        if absolute.is_absolute() {
            return absolute;
        }
        let mut rest = value;
        let mut base = &self.base_dir;
        for (token, dir) in [
            ("|gameinfo_path|", &self.game_dir),
            ("|all_source_engine_paths|", &self.base_dir),
        ] {
            if let Some((prefix, stripped)) = value.split_at_checked(token.len())
                && prefix.eq_ignore_ascii_case(token)
            {
                rest = stripped;
                base = dir;
                break;
            }
        }
        rest.split(['/', '\\'])
            .filter(|p| !p.is_empty() && *p != ".")
            .fold(base.clone(), |path, part| path.join(part))
    }

    fn mount_search_path(&mut self, path: SearchPath) -> Result<(), Error> {
        let SearchPath {
            ids,
            path,
            wildcard,
        } = path;
        if wildcard {
            let dir = path;
            let io_err = |source| Error::Io {
                path: dir.clone(),
                source,
            };
            if entry_metadata(&dir).map_err(io_err)?.is_none() {
                return Ok(());
            }
            let mut children = Vec::new();
            for entry in fs::read_dir(&dir).map_err(io_err)? {
                let entry = entry.map_err(io_err)?;
                if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                    children.push(entry.path());
                }
            }
            children.sort_by_cached_key(|path| search_path_key(path));
            let mut candidates = Vec::new();
            for child in children {
                let name = child
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                let Some(metadata) = entry_metadata(&child).map_err(|source| Error::Io {
                    path: child.clone(),
                    source,
                })?
                else {
                    continue;
                };
                if metadata.is_dir()
                    || (metadata.is_file() && name.to_ascii_lowercase().ends_with(".vpk"))
                {
                    candidates.push((child, metadata.is_dir()));
                }
            }
            if let Some(pair) = candidates.windows(2).find(|pair| {
                pair[0].0 != pair[1].0 && search_path_key(&pair[0].0) == search_path_key(&pair[1].0)
            }) {
                return Err(Error::Io {
                    path: dir,
                    source: io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "Wildcard mount candidates differ only in ASCII case: {} and {}",
                            pair[0].0.display(),
                            pair[1].0.display()
                        ),
                    ),
                });
            }
            let prefixes = candidates
                .iter()
                .enumerate()
                .filter_map(|(index, (path, directory))| {
                    if *directory {
                        return None;
                    }
                    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
                    name.strip_suffix("_dir.vpk")
                        .map(|prefix| (prefix.to_owned(), index))
                })
                .collect::<BTreeMap<_, _>>();
            for (index, (child, directory)) in candidates.into_iter().enumerate() {
                let name = child
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if name
                    .char_indices()
                    .map(|(length, _)| length)
                    .chain(std::iter::once(name.len()))
                    .any(|length| {
                        prefixes
                            .get(&name[..length])
                            .is_some_and(|preferred| index < *preferred)
                    })
                {
                    continue;
                }
                if directory {
                    self.add(ids.clone(), Mount::Directory(child))?;
                } else {
                    let vpk = Vpk::open(&child).map_err(|e| Error::Io {
                        path: child,
                        source: e,
                    })?;
                    self.add(ids.clone(), Mount::Pak(vpk))?;
                }
            }
            return Ok(());
        }

        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vpk"))
        {
            if let Some(index) = Vpk::resolve_index(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })? {
                let vpk = Vpk::open(&index).map_err(|source| Error::Io {
                    path: index,
                    source,
                })?;
                self.add(ids, Mount::Pak(vpk))?;
            }
        } else if entry_metadata(&path)
            .map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?
            .is_some_and(|metadata| metadata.is_dir())
        {
            self.add(ids, Mount::Directory(path))?;
        }
        Ok(())
    }

    fn add(&mut self, ids: Vec<String>, mount: Mount) -> Result<(), Error> {
        let key = mount.identity()?;
        let locations = self
            .mounts
            .iter()
            .map(|mounted| mounted.mount.identity())
            .collect::<Result<Vec<_>, _>>()?;
        let existing = locations.iter().position(|location| *location == key);
        let mut deferred = Vec::new();
        for id in ids {
            if deferred.contains(&id)
                || locations
                    .iter()
                    .zip(&self.mounts)
                    .any(|(location, mounted)| *location == key && mounted.ids.contains(&id))
            {
                continue;
            }
            if let Some(index) = existing
                && !self.mounts[index + 1..]
                    .iter()
                    .any(|mounted| mounted.ids.contains(&id))
            {
                self.mounts[index].ids.push(id);
            } else {
                deferred.push(id);
            }
        }
        if !deferred.is_empty() {
            const MAX_MOUNTED_VPK_DIRECTORY_BYTES: usize = 256 * 1024 * 1024;
            if let Mount::Pak(incoming) = &mount {
                self.mounts
                    .iter()
                    .filter_map(|mounted| match &mounted.mount {
                        Mount::Pak(pak) => Some(pak.directory_bytes()),
                        Mount::Directory(_) => None,
                    })
                    .try_fold(incoming.directory_bytes(), usize::checked_add)
                    .filter(|&bytes| bytes <= MAX_MOUNTED_VPK_DIRECTORY_BYTES)
                    .ok_or_else(|| Error::Io {
                        path: mount.location().into(),
                        source: io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Mounted VPK directory metadata exceeds 256 MiB",
                        ),
                    })?;
            }
            self.mounts.push(MountedPath {
                ids: deferred,
                mount,
            });
        }
        Ok(())
    }

    /// Reads a file from the `game` search path, where the engine looks for
    /// materials, models and other content.
    pub fn read(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.read_from(path, Some("game"))
    }

    /// Reads a file from mounts tagged with `id`, or from every mount.
    pub fn read_from(&self, path: &str, id: Option<&str>) -> io::Result<Option<Vec<u8>>> {
        self.read_from_limited(path, id, usize::MAX)
    }

    pub fn contains(&self, path: &str) -> io::Result<bool> {
        let path = asset_relative(path)?;
        if path.is_empty() {
            return Ok(false);
        }
        for mounted in self
            .mounts
            .iter()
            .filter(|mount| mount.ids.iter().any(|id| id == "game"))
        {
            let found = match &mounted.mount {
                Mount::Pak(pak) => pak.contains(&path)?,
                Mount::Directory(root) => self.directory_asset(root, &path, None)?.is_some(),
            };
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn read_limited(&self, path: &str, maximum: usize) -> io::Result<Option<Vec<u8>>> {
        self.read_from_limited(path, Some("game"), maximum)
    }

    pub fn asset_origin(&self, path: &str) -> io::Result<Option<AssetOrigin>> {
        self.asset_lookup(path, usize::MAX, None)
            .map(|(origin, _)| origin)
    }

    pub fn read_asset_limited(
        &self,
        path: &str,
        maximum: usize,
    ) -> io::Result<Option<MountedAsset>> {
        self.read_asset_limited_with_trace(path, maximum, None)
    }

    pub fn read_asset_limited_with_trace(
        &self,
        path: &str,
        maximum: usize,
        trace_limits: Option<SourceTraceLimits>,
    ) -> io::Result<Option<MountedAsset>> {
        let mut trace = SourceTrace::new(trace_limits);
        trace.check_path(Path::new(path))?;
        let path = asset_relative(path)?;
        if path.is_empty() {
            return Ok(None);
        }
        for mounted in self
            .mounts
            .iter()
            .filter(|mount| mount.ids.iter().any(|id| id == "game"))
        {
            if trace_limits.is_none() {
                trace = SourceTrace::default();
            }
            let asset = match &mounted.mount {
                Mount::Directory(root) => {
                    let Some(file) = self.directory_asset(root, &path, Some(&mut trace))? else {
                        continue;
                    };
                    Some(MountedAsset {
                        data: file.read(maximum)?,
                        origin: AssetOrigin::Directory {
                            mount: root.clone(),
                            file: file.path,
                        },
                    })
                }
                Mount::Pak(pak) => {
                    if trace_limits.is_some() {
                        trace.file(pak.path())?;
                    }
                    match pak.asset_source_paths_limited(&path, maximum)? {
                        Some(files) => {
                            if trace_limits.is_some() {
                                for file in &files {
                                    trace.file(file)?;
                                }
                            }
                            pak.read_limited(&path, maximum)?.map(|data| MountedAsset {
                                data,
                                origin: AssetOrigin::Vpk {
                                    index: pak.path().to_owned(),
                                    files,
                                },
                            })
                        }
                        None => None,
                    }
                }
            };
            if asset.is_some() {
                return Ok(asset);
            }
        }
        Ok(None)
    }

    /// Resolve the same `game` asset as [`Self::read`], including higher-priority lookup dependencies.
    /// Changed VPK indexes and dangling lookup symlinks require a content reload.
    pub fn asset_source_paths(&self, path: &str) -> io::Result<Option<AssetSourcePaths>> {
        self.asset_source_paths_limited(path, usize::MAX)
    }

    pub fn asset_source_paths_limited(
        &self,
        path: &str,
        maximum: usize,
    ) -> io::Result<Option<AssetSourcePaths>> {
        self.asset_source_paths_limited_with_trace(path, maximum, None)
    }

    pub fn asset_source_paths_limited_with_trace(
        &self,
        path: &str,
        maximum: usize,
        trace_limits: Option<SourceTraceLimits>,
    ) -> io::Result<Option<AssetSourcePaths>> {
        let (found, sources) = self.asset_lookup(path, maximum, trace_limits)?;
        Ok(found.map(|_| sources))
    }

    /// Returns lookup dependencies even when the asset is absent.
    pub fn asset_lookup_paths(&self, path: &str) -> io::Result<AssetSourcePaths> {
        self.asset_lookup_paths_with_trace(path, None)
    }

    pub fn asset_lookup_paths_with_trace(
        &self,
        path: &str,
        trace_limits: Option<SourceTraceLimits>,
    ) -> io::Result<AssetSourcePaths> {
        self.asset_lookup(path, usize::MAX, trace_limits)
            .map(|(_, sources)| sources)
    }

    fn asset_lookup(
        &self,
        path: &str,
        maximum: usize,
        trace_limits: Option<SourceTraceLimits>,
    ) -> io::Result<(Option<AssetOrigin>, AssetSourcePaths)> {
        let mut sources = SourceTrace::new(trace_limits);
        sources.check_path(Path::new(path))?;
        let path = asset_relative(path)?;
        if path.is_empty() {
            return Ok((None, AssetSourcePaths::default()));
        }
        for mounted in self
            .mounts
            .iter()
            .filter(|mount| mount.ids.iter().any(|id| id == "game"))
        {
            let found = match &mounted.mount {
                Mount::Pak(pak) => {
                    sources.file(pak.path())?;
                    if let Some(paths) = pak.asset_source_paths_limited(&path, maximum)? {
                        for file in &paths {
                            sources.file(file)?;
                        }
                        Some(AssetOrigin::Vpk {
                            index: pak.path().to_owned(),
                            files: paths,
                        })
                    } else {
                        None
                    }
                }
                Mount::Directory(root) => {
                    let Some(file) = self.directory_asset(root, &path, Some(&mut sources))? else {
                        continue;
                    };
                    check_file_size(file.size, maximum)?;
                    sources.file(&file.path)?;
                    Some(AssetOrigin::Directory {
                        mount: root.clone(),
                        file: file.path,
                    })
                }
            };
            if found.is_some() {
                sources.finish();
                return Ok((found, sources.paths));
            }
        }
        sources.finish();
        Ok((None, sources.paths))
    }

    pub fn read_from_limited(
        &self,
        path: &str,
        id: Option<&str>,
        maximum: usize,
    ) -> io::Result<Option<Vec<u8>>> {
        let path = asset_relative(path)?;
        if path.is_empty() {
            return Ok(None);
        }
        for mounted in &self.mounts {
            if id.is_some_and(|id| !mounted.ids.iter().any(|m| m == id)) {
                continue;
            }
            let data = match &mounted.mount {
                Mount::Pak(pak) => pak.read_limited(&path, maximum)?,
                Mount::Directory(root) => self
                    .directory_asset(root, &path, None)?
                    .map(|file| file.read(maximum))
                    .transpose()?,
            };
            if let Some(data) = data {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }

    /// Every file on the `game` search path under `dir` (e.g. `materials`)
    /// ending in `extension` (e.g. `.vmt`), normalized, sorted, without
    /// duplicates.
    pub fn list(&self, dir: &str, extension: &str) -> io::Result<Vec<String>> {
        let dir = asset_relative(dir)?;
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let extension = extension.to_ascii_lowercase();
        let mut files = Vec::new();
        for mounted in self
            .mounts
            .iter()
            .filter(|m| m.ids.iter().any(|id| id == "game"))
        {
            match &mounted.mount {
                Mount::Pak(vpk) => {
                    vpk.verify_index()?;
                    files.extend(
                        vpk.paths()
                            .filter(|p| p.starts_with(&prefix) && p.ends_with(&extension))
                            .map(str::to_owned),
                    );
                    vpk.verify_index()?;
                }
                Mount::Directory(root) => {
                    if let Some(cache) = self.cache_at(root) {
                        for (name, entry) in &cache.files {
                            if name.starts_with(&prefix) && name.ends_with(&extension) {
                                let path = root.join(name);
                                if !entry.current(&path)? {
                                    return Err(cache_changed(&path));
                                }
                                files.push(name.clone());
                            }
                        }
                        continue;
                    }
                    let Some(start) =
                        find_case_insensitive(root, &dir, CaseMatch::ExactFirst, None)?
                    else {
                        continue;
                    };
                    let boundary = root.canonicalize()?;
                    let mut seen = HashSet::new();
                    let mut stack = vec![start];
                    while let Some(dir) = stack.pop() {
                        let Some(canonical) = existing(&dir, dir.canonicalize())? else {
                            continue;
                        };
                        if !canonical.starts_with(&boundary) || !seen.insert(canonical) {
                            continue;
                        }
                        let Some(entries) = existing(&dir, fs::read_dir(&dir))? else {
                            continue;
                        };
                        for entry in entries {
                            let entry = entry?;
                            let path = entry.path();
                            let Some(canonical) = existing(&path, path.canonicalize())? else {
                                continue;
                            };
                            if !canonical.starts_with(&boundary) {
                                continue;
                            }
                            let Some(metadata) = existing(&path, fs::metadata(&path))? else {
                                continue;
                            };
                            if metadata.is_dir() {
                                stack.push(path);
                            } else if metadata.is_file()
                                && let Some(relative) = path
                                    .strip_prefix(root)
                                    .ok()
                                    .and_then(|p| p.to_str())
                                    .map(normalize)
                                    .filter(|p| p.ends_with(&extension))
                            {
                                files.push(relative);
                            }
                        }
                    }
                }
            }
        }
        files.sort_unstable();
        files.dedup();
        Ok(files)
    }
}

fn find_block<'a>(nodes: &'a [Node], path: &[&str]) -> Option<&'a [Node]> {
    let (first, rest) = path.split_first()?;
    let children = nodes
        .iter()
        .find(|n| n.key.eq_ignore_ascii_case(first))?
        .children()?;
    if rest.is_empty() {
        Some(children)
    } else {
        find_block(children, rest)
    }
}
