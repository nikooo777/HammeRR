use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use source_formats::{
    bsp::{PakArchive, PakEntry, PakLimits},
    fgd::Catalog,
    gamefs::{GameFs, Mount, MountedPath},
    sound,
    vmf::{
        Vmf,
        portable::{MapAssets, asset_path, companion_stem, optional_base_mesh, required_base},
    },
    vmt,
};

use super::{Collection, Input};
use crate::{
    Control,
    asset_sources::{AssetSourceGuard, BuildMaterialSources, CapturedBuildAsset},
    instances,
};

pub struct Imports<'a> {
    pub roots: &'a [PathBuf],
    pub companion: Option<PakArchive>,
}

pub struct Prepared {
    pub assets: Arc<MapAssets>,
    guards: Vec<(Arc<GameFs>, AssetSourceGuard)>,
}

impl Prepared {
    pub fn verify_sources(&self, control: &Control) -> io::Result<()> {
        for (game, guard) in &self.guards {
            guard.verify_sources(game, control)?;
        }
        Ok(())
    }

    pub fn verify_metadata(&self) -> io::Result<()> {
        for (_, guard) in &self.guards {
            guard.verify_metadata()?;
        }
        Ok(())
    }
}

struct Layer {
    game: Arc<GameFs>,
    capture: BuildMaterialSources,
}

impl Layer {
    fn new(game: Arc<GameFs>) -> Self {
        Self {
            game,
            capture: BuildMaterialSources::portable(),
        }
    }

    fn read(&self, path: &str, maximum: usize) -> io::Result<Option<CapturedBuildAsset>> {
        self.game.validate_case_identity(path)?;
        self.capture.read_asset(&self.game, path, maximum)
    }

    fn guard(self, control: &Control) -> Result<(Arc<GameFs>, AssetSourceGuard), String> {
        let guard = self
            .capture
            .source_guard(&self.game, control)
            .map_err(|e| e.to_string())?;
        Ok((self.game, guard))
    }
}

enum Mode {
    Refresh(Layer),
    Compile,
}

pub(super) struct Package {
    mode: Mode,
    game: Layer,
    base: Layer,
    pub(super) assets: BTreeMap<String, Vec<u8>>,
    base_paths: BTreeSet<String>,
    read_bytes: usize,
    control: Control,
}

impl Package {
    pub(super) fn refreshing(&self) -> bool {
        matches!(self.mode, Mode::Refresh(_))
    }

    fn new(vmf: &Vmf, game: &Arc<GameFs>, base: Arc<GameFs>, mode: Mode, control: Control) -> Self {
        let mut assets = BTreeMap::new();
        let mut base_paths = BTreeSet::new();
        if let Some(previous) = &vmf.assets {
            assets.extend(
                previous
                    .entries()
                    .iter()
                    .map(|entry| (entry.name.clone(), entry.data.clone())),
            );
            if matches!(mode, Mode::Compile) {
                base_paths.clone_from(previous.base_dependencies());
            }
        }
        Self {
            mode,
            game: Layer::new(game.clone()),
            base: Layer::new(base),
            assets,
            base_paths,
            read_bytes: 0,
            control,
        }
    }

    fn retain(&mut self, path: String, bytes: Vec<u8>) -> Result<(), String> {
        let limits = PakLimits::default();
        let previous = self.assets.get(&path);
        let total = self.assets.values().map(Vec::len).sum::<usize>()
            - previous.map_or(0, Vec::len)
            + bytes.len();
        if total > limits.max_total_bytes
            || (previous.is_none() && self.assets.len() >= limits.max_entries)
        {
            return Err(format!(
                "Portable asset budget exceeded while adding {path}"
            ));
        }
        self.base_paths.remove(&path);
        self.assets.insert(path, bytes);
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), String> {
        self.read_bytes = self
            .read_bytes
            .checked_add(bytes)
            .ok_or("Portable dependency read budget overflow")?;
        if self.read_bytes > 512 * 1024 * 1024 {
            return Err("Portable dependencies exceed the 512 MiB source-read budget".into());
        }
        Ok(())
    }

    pub(super) fn read(
        &mut self,
        path: &str,
        from: &str,
        maximum: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        self.control.checkpoint()?;
        let maximum = maximum.min(PakLimits::default().max_entry_bytes);
        let read = |layer: &Layer| {
            layer
                .read(path, maximum)
                .map_err(|error| format!("{from} → {path}: {error}"))
        };
        let imported = match &self.mode {
            Mode::Refresh(roots) => read(roots)?,
            Mode::Compile => None,
        };
        let asset = if let Some(asset) = imported {
            asset
        } else if let Some(bytes) = self.assets.get(path) {
            if bytes.len() > maximum {
                return Err(format!("{from} → {path}: exceeds {maximum} bytes"));
            }
            let bytes = bytes.clone();
            self.charge(bytes.len())?;
            return Ok(Some(bytes));
        } else if let Some(asset) = read(&self.game)? {
            asset
        } else if self.base_paths.contains(path) && !optional_base_mesh(path, &self.base_paths) {
            return Err(format!("{from} → unavailable base content: {path}"));
        } else {
            return Ok(None);
        };
        let bytes = asset.bytes();
        self.charge(bytes.len())?;
        match self.mode {
            Mode::Compile => {
                if !self.base_paths.contains(path) && !optional_base_mesh(path, &self.base_paths) {
                    return Err(format!(
                        "{from} → unlisted {path}. Refresh the portable VMF in HammeRR."
                    ));
                }
                if !self.matches_base(path, bytes)? {
                    return Err(format!(
                        "Base content {path} is overridden or missing from the CS:S archives. Refresh the portable VMF in HammeRR."
                    ));
                }
            }
            Mode::Refresh(_) => {
                if !self.assets.contains_key(path) && self.matches_base(path, bytes)? {
                    self.base_paths.insert(path.into());
                } else {
                    self.retain(path.into(), bytes.to_vec())?;
                }
            }
        }
        Ok(Some(bytes.to_vec()))
    }

    pub(super) fn destination_script(
        &mut self,
        path: &str,
        limit: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        if matches!(self.mode, Mode::Compile)
            && !self.assets.contains_key(path)
            && !self.base_paths.contains(path)
        {
            let Some(asset) = self
                .game
                .read(path, limit)
                .map_err(|e| format!("Destination script {path}: {e}"))?
            else {
                return Ok(None);
            };
            self.charge(asset.bytes().len())?;
            return Ok(Some(asset.bytes().to_vec()));
        }
        self.read(path, "destination map script", limit)
    }

    pub(super) fn rename_script(
        &mut self,
        source: &str,
        target: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        self.assets.remove(source);
        self.base_paths.remove(source);
        if !self.assets.contains_key(target) && !self.base_paths.contains(target) {
            self.retain(target.into(), bytes.to_vec())?;
        }
        Ok(())
    }

    pub(super) fn matches_base(&self, path: &str, bytes: &[u8]) -> Result<bool, String> {
        Ok(self
            .base
            .read(path, PakLimits::default().max_entry_bytes)
            .map_err(|e| format!("Base-game dependency {path}: {e}"))?
            .is_some_and(|asset| asset.bytes() == bytes))
    }

    pub(super) fn base_preloaded(&self, manifest: &str) -> Result<BTreeSet<String>, String> {
        let Some(asset) = self
            .base
            .read(manifest, sound::MAX_SCRIPT_BYTES)
            .map_err(|e| format!("Base sound manifest: {e}"))?
        else {
            return Ok(BTreeSet::new());
        };
        let text = std::str::from_utf8(asset.bytes()).map_err(|e| e.to_string())?;
        Ok(sound::manifest_scripts(text)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|script| script.preload)
            .map(|script| script.path)
            .collect())
    }

    fn collect(
        mut self,
        vmf: &Vmf,
        catalog: Option<&Catalog>,
        source: Option<&Path>,
        destination: Option<&Path>,
    ) -> Result<Prepared, String> {
        let control = self.control.clone();
        let mut imported = self.assets.keys().cloned().collect::<Vec<_>>();
        if matches!(self.mode, Mode::Compile) {
            imported.extend(
                required_base(&self.base_paths)
                    .filter(|path| {
                        path.ends_with(".mdl")
                            || path.ends_with(".vtx")
                            || companion_stem(path).is_some()
                    })
                    .cloned(),
            );
        }
        let mut collection = Collection::new(Input::Package(&mut self), source, destination);
        collection.prepare_level_sounds()?;
        collection.surface_property("default", "map surface defaults")?;
        collection.world(vmf)?;
        collection.prepare_particles(vmf)?;
        for path in imported {
            collection.enqueue(path, "imported package")?;
        }
        for solid in vmf.solids() {
            control.checkpoint()?;
            for side in &solid.sides {
                if let Some(message) = instances::unresolved_material(solid.id, side) {
                    return Err(message);
                }
                collection.brush_material(
                    vmt::material_path(&side.material),
                    format!("brush {} side {}", solid.id, side.id),
                )?;
            }
        }
        for entity in &vmf.entities {
            control.checkpoint()?;
            collection.entity(entity, catalog, false, None)?;
        }
        collection.retain_soundscapes(vmf)?;
        while let Some(result) = collection.next() {
            control.checkpoint()?;
            result?;
        }
        drop(collection);
        let base_paths = required_base(&self.base_paths)
            .cloned()
            .collect::<BTreeSet<_>>();
        if matches!(self.mode, Mode::Compile) {
            for path in &base_paths {
                if !self
                    .game
                    .capture
                    .is_observed(path)
                    .map_err(|e| e.to_string())?
                {
                    self.read(
                        path,
                        "declared base dependency",
                        PakLimits::default().max_entry_bytes,
                    )?;
                }
            }
        }
        let archive = PakArchive {
            entries: self
                .assets
                .into_iter()
                .map(|(name, data)| PakEntry { name, data })
                .collect(),
        };
        let assets = match &vmf.assets {
            Some(previous) if previous.same_content(&archive, &base_paths) => previous.clone(),
            Some(previous) if previous.same_assets(&archive) => Arc::new(
                previous
                    .with_base_dependencies(base_paths)
                    .map_err(|e| e.to_string())?,
            ),
            _ => Arc::new(MapAssets::new(archive, base_paths).map_err(|e| e.to_string())?),
        };
        let mut guards = vec![self.game.guard(&control)?, self.base.guard(&control)?];
        if let Mode::Refresh(roots) = self.mode {
            guards.push(roots.guard(&control)?);
        }
        Ok(Prepared { assets, guards })
    }
}

pub fn refresh(
    vmf: &Vmf,
    game: &Arc<GameFs>,
    base: &Arc<GameFs>,
    catalog: &Catalog,
    imports: Imports<'_>,
    source: Option<&Path>,
    destination: Option<&Path>,
) -> Result<Prepared, String> {
    if imports.roots.len() > 32 {
        return Err("Choose at most 32 content roots".into());
    }
    let mut roots = GameFs::default();
    for root in imports.roots {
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
    let mode = Mode::Refresh(Layer::new(Arc::new(roots)));
    let mut package = Package::new(vmf, game, base.clone(), mode, Control::default());
    if let Some(archive) = imports.companion {
        let mut names = BTreeSet::new();
        for entry in archive.entries {
            let name = asset_path(&entry.name).map_err(|e| e.to_string())?;
            if !names.insert(name.clone()) {
                return Err(format!(
                    "Case-colliding companion BSP entry: {}",
                    entry.name
                ));
            }
            package.retain(name, entry.data)?;
        }
    }
    package.collect(vmf, Some(catalog), source, destination)
}

pub fn prepare_for_compile(
    vmf: &mut Vmf,
    map: &Path,
    output: &Path,
    game: &Arc<GameFs>,
    definitions: Option<&Catalog>,
    control: &Control,
) -> Result<Option<Prepared>, String> {
    let Some(assets) = &vmf.assets else {
        return Ok(None);
    };
    control.checkpoint()?;
    let base = if assets.base_dependencies().is_empty() {
        game.css_archives()
    } else {
        game.css_base_game()?
    };
    let package = Package::new(vmf, game, Arc::new(base), Mode::Compile, control.clone());
    let prepared = package.collect(vmf, definitions, Some(map), Some(output))?;
    vmf.assets = Some(prepared.assets.clone());
    Ok(Some(prepared))
}
