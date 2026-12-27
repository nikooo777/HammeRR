use std::cell::RefCell;
use std::path::{Path, PathBuf};

use native_runtime::{CaptureEnvironment, ContentMount};
use serde_json::{Value, json};
use source_formats::gamefs::GameFs;

use super::{Actor, Session};

#[derive(Default)]
pub(super) struct State {
    engine_root: Option<PathBuf>,
    steam_root: Option<PathBuf>,
    cache: RefCell<Option<(u64, Result<CaptureEnvironment, String>)>>,
}

impl State {
    pub(super) fn engine_root(&self) -> Option<&Path> {
        self.engine_root.as_deref()
    }

    pub(super) fn steam_root(&self) -> Option<&Path> {
        self.steam_root.as_deref()
    }

    pub(super) fn adopt(&mut self, engine_root: Option<PathBuf>, steam_root: Option<PathBuf>) {
        self.engine_root = engine_root;
        self.steam_root = steam_root;
        self.invalidate();
    }

    pub(super) fn invalidate(&self) {
        *self.cache.borrow_mut() = None;
    }
}

fn checked_engine(path: &Path) -> Result<PathBuf, String> {
    let root = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !root.join("cstrike_linux64").is_file() || !root.join("cstrike/gameinfo.txt").is_file() {
        return Err("Native engine root must be the selected Linux CS:S installation".into());
    }
    Ok(root)
}

impl Session {
    pub(super) fn resolve_native_capture(
        game: &GameFs,
        engine: Option<&Path>,
        steam: Option<&Path>,
    ) -> Result<CaptureEnvironment, String> {
        let engine_root = checked_engine(engine.unwrap_or(&game.base_dir))?;
        let environment = CaptureEnvironment {
            engine_root,
            steam_root: steam.map(Path::to_owned).unwrap_or_default(),
            mounts: game
                .mounts
                .iter()
                .map(|mount| ContentMount {
                    ids: mount.ids.clone(),
                    path: mount.mount.location().to_owned(),
                })
                .collect(),
        };
        let environment =
            native_runtime::resolve_environment(&environment).map_err(|e| e.to_string())?;
        native_runtime::validate_environment(&environment).map_err(|e| e.to_string())?;
        Ok(environment)
    }

    pub(super) fn capture_environment(&self, game: &GameFs) -> Result<CaptureEnvironment, String> {
        let current = std::ptr::eq(self.game(), game);
        if current
            && let Some((epoch, cached)) = self.native_capture.cache.borrow().as_ref()
            && *epoch == self.content_epoch
        {
            return cached.clone();
        }
        let resolved = Self::resolve_native_capture(
            game,
            self.native_capture.engine_root.as_deref(),
            self.native_capture.steam_root.as_deref(),
        );
        if current {
            *self.native_capture.cache.borrow_mut() = Some((self.content_epoch, resolved.clone()));
        }
        resolved
    }

    pub fn native_capture_runtime(&self) -> Value {
        let environment = self.capture_environment(self.game());
        json!({
            "configured_engine_root":self.native_capture.engine_root,
            "configured_steam_root":self.native_capture.steam_root,
            "engine_root":environment.as_ref().ok().map(|e|&e.engine_root),
            "steam_root":environment.as_ref().ok().map(|e|&e.steam_root),
            "steam_root_source":if self.native_capture.steam_root.is_some(){"configured"}else{"running_steam_client"},
            "ready":environment.is_ok(),
            "native_activity":self.native_activity_status(),
            "reason":environment.as_ref().err(),
            "editable":!self.compiling()&&!self.closing,
            "channel":if self.compile_options().lighting == compiler::LightingMode::DirectLdrHdr {"ldr_hdr"}else{"ldr"},
            "supported_channels":["ldr","hdr"], "default_sample_size":native_runtime::DEFAULT_SAMPLE_EDGE, "maximum_sample_size":native_runtime::MAX_CUBE_EDGE,
        })
    }

    pub fn configure_native_capture_runtime(
        &mut self,
        actor: Actor,
        engine_root: Option<&Path>,
        steam_root: Option<&Path>,
    ) -> Result<Value, String> {
        if self.compiling() || self.closing {
            return Err(
                "Wait for the active build to finish before changing the native runtime".into(),
            );
        }
        let engine_root = engine_root.map(checked_engine).transpose()?;
        let steam_root = steam_root
            .map(|path| path.canonicalize().map_err(|e| e.to_string()))
            .transpose()?;
        if engine_root != self.native_capture.engine_root
            || steam_root != self.native_capture.steam_root
        {
            Self::resolve_native_capture(
                self.game(),
                engine_root.as_deref(),
                steam_root.as_deref(),
            )?;
            self.native_capture.engine_root = engine_root;
            self.native_capture.steam_root = steam_root;
            *self.native_capture.cache.borrow_mut() = None;
            self.advance_content_epoch();
            self.log(actor, "Changed native reflection capture runtime");
            self.remember_current_map_context();
        }
        Ok(self.native_capture_runtime())
    }
}
