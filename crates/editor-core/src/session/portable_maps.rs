use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use source_formats::{
    bsp::{PakArchive, PakLimits},
    file_publication::{BoundDestination, Policy},
    gamefs::GameFs,
    vmf::{
        Vmf,
        portable::{MAX_VMF_BYTES, MapAssets},
    },
};

use super::{Actor, Session};
use crate::{bounded_file::Source, path_claims::overlaps};

mod dependencies;
pub(super) use dependencies::{Prepared, Sources};

impl Sources {
    fn companion_path(&self) -> Option<PathBuf> {
        self.bsp
            .as_ref()
            .map(|claim| claim.destination().authored_path().to_owned())
    }

    fn refresh_companion(&self, claims: &crate::path_claims::Binding) -> Result<(), String> {
        if let Some(claim) = &self.bsp {
            let bound = claim.destination();
            if bound.verify().is_err() {
                let current = claims.companion(bound.authored_path())?;
                if current.destination().claim_slots() != bound.claim_slots() {
                    return Err(
                        "Companion BSP path changed. Attach the intended file again.".into(),
                    );
                }
                claim.published(current.destination());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Attach,
    Share,
    ExportPlain,
    ExportAssets,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub action: Action,
    pub source_vmf: Option<PathBuf>,
    pub destination: Option<PathBuf>,
    pub companion_bsp: Option<PathBuf>,
    #[serde(default)]
    pub content_roots: Vec<PathBuf>,
}

fn cache_directory() -> Result<PathBuf, String> {
    crate::recovery::default_directory().map(|path| path.join("map-assets"))
}

impl Session {
    pub fn portable_map_state(&self) -> Value {
        let assets = self.document.vmf().assets.as_deref();
        let limits = PakLimits::default();
        json!({
            "enabled": assets.is_some(),
            "files": assets.map_or(0, |p| p.entries().len()),
            "decoded_bytes": assets.map_or(0, MapAssets::decoded_bytes),
            "compressed_bytes": assets.map_or(0, MapAssets::compressed_bytes),
            "sha256": assets.map(MapAssets::digest),
            "base_dependencies": assets.map_or(0, |p| p.base_dependencies().len()),
            "source_bsp": self.portable_sources.companion_path(),
            "content_roots": self.portable_sources.roots,
            "version": 1,
            "limits": {
                "files": limits.max_entries,
                "file_bytes": limits.max_entry_bytes,
                "decoded_bytes": limits.max_total_bytes,
                "archive_bytes": limits.max_archive_bytes
            }
        })
    }

    pub(super) fn prepare_map_asset_game(
        &self,
        game: &Arc<GameFs>,
        assets: Option<&MapAssets>,
    ) -> Result<Arc<GameFs>, String> {
        game.prepare_map_assets(assets, cache_directory)
    }

    fn portable_base_game(&self) -> Result<Arc<GameFs>, String> {
        let configured = self
            .current_content_profile_config()
            .and_then(|config| config.engine_root)
            .map(|root| root.join("cstrike/gameinfo.txt"));
        let path = configured
            .or_else(|| {
                self.game
                    .base_dir
                    .join("cstrike/gameinfo.txt")
                    .is_file()
                    .then(|| self.game.base_dir.join("cstrike/gameinfo.txt"))
            })
            .or_else(crate::steam::find_css_gameinfo)
            .ok_or("Base CS:S content is unavailable; select its content profile")?;
        let base = GameFs::from_gameinfo(&path)
            .map_err(|e| e.to_string())?
            .css_base_game()?;
        Ok(Arc::new(base))
    }

    pub(super) fn refresh_portable_map(
        &self,
        vmf: &mut Vmf,
        destination: &Path,
    ) -> Result<Option<Prepared>, String> {
        if vmf.assets.is_none() {
            return Ok(None);
        }
        self.portable_sources.refresh_companion(&self.file_claims)?;
        let prepared = dependencies::collect(
            vmf,
            &self.game,
            &self.portable_base_game()?,
            &self.definitions,
            &self.portable_sources,
            self.map_script_source(),
            Some(destination),
        )?;
        vmf.assets = Some(prepared.package.assets.clone());
        Ok(Some(prepared))
    }

    fn reserve_export(
        &self,
        destination: &Path,
        action: Action,
        input: Option<&Source>,
    ) -> Result<super::MapOutput, String> {
        let extension = if matches!(action, Action::ExportAssets) {
            "zip"
        } else {
            "vmf"
        };
        if !destination
            .extension()
            .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        {
            return Err(format!("Choose a .{extension} export destination"));
        }
        let bound = BoundDestination::capture(destination, Policy::FollowSource)
            .map_err(|e| e.to_string())?;
        if let Some(input) = input {
            let source = BoundDestination::capture(input.target(), Policy::DirectSource)
                .map_err(|e| e.to_string())?;
            if overlaps(&source, &bound) {
                return Err("Choose a different export file to preserve the source VMF".into());
            }
        }
        let output = self.reserve_map_output(&bound)?;
        output.claim.check_export()?;
        Ok(output)
    }

    pub fn portable_map(&mut self, actor: Actor, options: Options) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.ensure_partitions_resolved()?;
        self.ensure_entity_placement_resolved()?;
        self.ensure_entity_gallery_resolved()?;
        self.ensure_bulk_entities_resolved()?;
        self.ensure_rename_decided()?;
        if self.compiling() || self.content_profile_worker_busy() {
            return Err(
                "Wait for active compilation or content changes before portable sharing".into(),
            );
        }
        if matches!(options.action, Action::Attach)
            && (options.source_vmf.is_some() || options.destination.is_some())
        {
            return Err("Attach uses the current map and accepts no source/destination VMF".into());
        }
        if !matches!(options.action, Action::Attach) && options.destination.is_none() {
            return Err("Choose an explicit export destination".into());
        }
        if matches!(options.action, Action::ExportPlain | Action::ExportAssets)
            && (options.companion_bsp.is_some() || !options.content_roots.is_empty())
        {
            return Err("Import content with Attach or Share before unpacked export".into());
        }
        let input = options
            .source_vmf
            .as_ref()
            .map(|path| Source::capture(path, MAX_VMF_BYTES as u64).map_err(|e| e.to_string()))
            .transpose()?;
        let export = match options.destination.as_deref() {
            Some(path) => Some((
                path,
                self.reserve_export(path, options.action, input.as_ref())?,
            )),
            None => None,
        };
        let mut vmf = match &input {
            Some(source) => {
                let bytes = source.clone().read().map_err(|e| e.to_string())?;
                Vmf::parse(std::str::from_utf8(&bytes).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
            }
            None => self.document.snapshot_for_save(),
        };
        let sources;
        let prepared = if matches!(options.action, Action::Attach | Action::Share) {
            sources = if input.is_none()
                && options.companion_bsp.is_none()
                && options.content_roots.is_empty()
            {
                self.portable_sources.refresh_companion(&self.file_claims)?;
                self.portable_sources.clone()
            } else {
                Sources {
                    bsp: options
                        .companion_bsp
                        .as_deref()
                        .map(|path| self.file_claims.companion(path))
                        .transpose()?,
                    roots: options.content_roots,
                }
            };
            let source_game = if options.source_vmf.is_some() {
                Arc::new(
                    self.game
                        .with_map_assets(None, Path::new(""))
                        .map_err(|e| e.to_string())?,
                )
            } else {
                self.game.clone()
            };
            let prepared = dependencies::collect(
                &vmf,
                &source_game,
                &self.portable_base_game()?,
                &self.definitions,
                &sources,
                options.source_vmf.as_deref().or(self.map_script_source()),
                options.destination.as_deref(),
            )?;
            vmf.assets = Some(prepared.package.assets.clone());
            if matches!(options.action, Action::Attach) {
                let game = self.prepare_map_asset_game(&self.game, vmf.assets.as_deref())?;
                prepared.verify()?;
                self.document.set_map_assets(vmf.assets);
                self.portable_sources = sources;
                self.game = game;
                self.reset_mounted_content_assets();
                self.content_sources_changed(None);
                self.changed();
                self.log(
                    actor,
                    "Attached portable map assets; Save will retain and refresh the package",
                );
                return Ok(self.portable_map_state());
            }
            Some(prepared)
        } else {
            None
        };
        if let Some(input) = &input {
            input.verify().map_err(|e| e.to_string())?;
        }
        let (destination, mut output) = export.ok_or("Missing export destination")?;
        let assets = vmf.assets.clone();
        let bytes = match options.action {
            Action::ExportAssets => PakArchive {
                entries: assets
                    .as_ref()
                    .ok_or("This VMF has no packaged assets")?
                    .entries()
                    .to_vec(),
            }
            .to_bytes(Default::default())
            .map_err(|e| e.to_string())?,
            _ => {
                if matches!(options.action, Action::ExportPlain) {
                    vmf.assets = None;
                }
                super::serialize_map(&vmf)?.into_bytes()
            }
        };
        if matches!(options.action, Action::ExportAssets) && bytes.len() > MAX_VMF_BYTES {
            return Err("Portable output exceeds 160 MiB".into());
        }
        output.write(&bytes)?;
        if let Some(prepared) = &prepared {
            prepared.verify()?;
        }
        if let Some(input) = &input {
            input.verify().map_err(|e| e.to_string())?;
        }
        output.claim.check_export()?;
        let (_, warning) = output.commit()?;
        self.log(
            actor,
            format!("exported {}", super::file_label(destination)),
        );
        Ok(
            json!({"path":destination,"files":assets.as_ref().map_or(0,|p|p.entries().len()),"decoded_bytes":assets.as_ref().map_or(0,|p|p.decoded_bytes()),"sha256":assets.as_ref().map(|p|p.digest()),"warning":warning,"map_data":"preserved; packaging does not repair or validate map geometry"}),
        )
    }
}
