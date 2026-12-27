use std::{fs, io::Write};

use compiler::{
    MAX_GENERATED_DETAIL_DICTIONARY_BYTES, generated_detail_dictionary_path,
    parse_generated_detail_dictionary,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use source_formats::{
    file_publication::{BoundDestination, Policy},
    gamefs::AssetOrigin,
};

use crate::bounded_file::Source;

use super::{Actor, Session};

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    draft: Option<Draft>,
}

impl State {
    pub(super) fn draft_token(&self) -> Option<u64> {
        self.draft.as_ref().map(|draft| draft.token)
    }

    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.draft
            .as_ref()
            .filter(|draft| draft.dirty)
            .map(|draft| serde_json::json!([draft.edits, draft.token]))
    }

    fn draft_mut(&mut self, actor: Actor, token: u64) -> Result<&mut Draft, String> {
        self.draft
            .as_mut()
            .filter(|draft| draft.token == token && draft.owner == actor)
            .ok_or_else(|| "The detail dictionary edit expired. Open it again.".into())
    }

    pub(super) fn clear(&mut self) {
        self.draft = None;
    }
}

struct Draft {
    token: u64,
    owner: Actor,
    edits: u64,
    dirty: bool,
    document: u64,
    content: u64,
    path: String,
    origin: AssetOrigin,
    source: Source,
    destination: BoundDestination,
    permissions: fs::Permissions,
    original: [u8; 32],
}

#[derive(Serialize)]
pub struct DetailDictionary {
    pub token: Option<String>,
    pub path: String,
    pub file: String,
    pub text: String,
    pub read_only_reason: Option<&'static str>,
}

#[derive(Serialize)]
pub struct DetailDictionarySave {
    pub changed: bool,
    pub warning: Option<String>,
}

impl Session {
    pub fn open_detail_dictionary(&mut self, actor: Actor) -> Result<DetailDictionary, String> {
        self.ensure_not_closing()?;
        if self
            .detail_dictionary
            .draft
            .as_ref()
            .is_some_and(|draft| draft.owner == Actor::User)
        {
            return Err("Save or cancel the open Detail dictionary window first".into());
        }
        let path = generated_detail_dictionary_path(self.document.vmf())?;
        let asset = self
            .game
            .read_asset_limited(&path, MAX_GENERATED_DETAIL_DICTIONARY_BYTES)
            .map_err(|error| format!("Detail dictionary {path}: {error}"))?
            .ok_or_else(|| format!("Detail dictionary {path} was not found"))?;
        let text = String::from_utf8(asset.data)
            .map_err(|error| format!("Detail dictionary {path}: {error}"))?;
        let packaged = self
            .document
            .vmf()
            .assets
            .as_ref()
            .is_some_and(|assets| assets.entries().iter().any(|entry| entry.name == path));
        let mut draft = None;
        let (file, read_only_reason) = match &asset.origin {
            AssetOrigin::Directory { mount, file } if !packaged => {
                let metadata = fs::symlink_metadata(file).map_err(|error| error.to_string())?;
                let permissions = metadata.permissions();
                let mount = mount.canonicalize().map_err(|error| error.to_string())?;
                let target = file.canonicalize().map_err(|error| error.to_string())?;
                let reason = if !metadata.is_file() || !target.starts_with(&mount) {
                    Some("The dictionary is a link or resolves outside its content root")
                } else if permissions.readonly() {
                    Some("The mounted dictionary file is read-only")
                } else {
                    let source =
                        Source::capture(file, MAX_GENERATED_DETAIL_DICTIONARY_BYTES as u64)
                            .map_err(|error| error.to_string())?;
                    let destination = BoundDestination::capture(file, Policy::ReplaceEntry)
                        .map_err(|error| error.to_string())?;
                    if destination
                        .physical_path()
                        .canonicalize()
                        .map_err(|error| error.to_string())?
                        != target
                        || source.clone().read().map_err(|error| error.to_string())?
                            != text.as_bytes()
                        || self
                            .game
                            .asset_origin(&path)
                            .map_err(|error| error.to_string())?
                            != Some(asset.origin.clone())
                    {
                        return Err("The mounted dictionary changed while opening it".into());
                    }
                    destination.verify().map_err(|error| error.to_string())?;
                    let token = self
                        .detail_dictionary
                        .serial
                        .checked_add(1)
                        .ok_or("Detail dictionary edit token limit reached")?;
                    self.detail_dictionary.serial = token;
                    draft = Some(Draft {
                        token,
                        owner: actor,
                        edits: 0,
                        dirty: false,
                        document: self.document_generation,
                        content: self.content_epoch,
                        path: path.clone(),
                        origin: asset.origin.clone(),
                        source,
                        destination,
                        permissions,
                        original: Sha256::digest(text.as_bytes()).into(),
                    });
                    None
                };
                (file.clone(), reason)
            }
            AssetOrigin::Directory { file, .. } => (
                file.clone(),
                Some("Packaged map dictionaries are read-only here"),
            ),
            AssetOrigin::Vpk { index, .. } => {
                (index.clone(), Some("Dictionaries in a VPK are read-only"))
            }
        };
        let token = draft.as_ref().map(|draft| draft.token.to_string());
        self.detail_dictionary.draft = draft;
        Ok(DetailDictionary {
            token,
            path,
            file: file.display().to_string(),
            text,
            read_only_reason,
        })
    }

    pub fn edit_detail_dictionary(&mut self, token: u64, dirty: bool) -> Result<(), String> {
        self.ensure_not_closing()?;
        let draft = self.detail_dictionary.draft_mut(Actor::User, token)?;
        draft.edits = draft
            .edits
            .checked_add(1)
            .ok_or("Detail dictionary edit limit reached")?;
        draft.dirty = dirty;
        Ok(())
    }

    pub fn cancel_detail_dictionary(&mut self, actor: Actor, token: u64) -> Result<(), String> {
        self.detail_dictionary.draft_mut(actor, token)?;
        self.detail_dictionary.clear();
        Ok(())
    }

    pub fn save_detail_dictionary(
        &mut self,
        actor: Actor,
        token: u64,
        text: &str,
    ) -> Result<DetailDictionarySave, String> {
        self.ensure_not_closing()?;
        if self.compiling() || self.instance_workers_busy() {
            return Err(
                "Finish the active build or content operation before saving the dictionary".into(),
            );
        }
        let draft = self.detail_dictionary.draft_mut(actor, token)?;
        if draft.document != self.document_generation
            || draft.content != self.content_epoch
            || draft.path != generated_detail_dictionary_path(self.document.vmf())?
        {
            return Err("The map or its content changed. Open the detail dictionary again.".into());
        }
        let bytes = text.as_bytes();
        parse_generated_detail_dictionary(bytes)?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let changed = digest != draft.original;
        let mut warning = None;
        let _claim = self.file_claims.source(draft.destination.clone())?;
        let stage = if changed {
            let mut stage = draft
                .destination
                .stage()
                .map_err(|error| error.to_string())?;
            stage.write_all(bytes).map_err(|error| error.to_string())?;
            stage
                .file()
                .set_permissions(draft.permissions.clone())
                .map_err(|error| error.to_string())?;
            Some(stage)
        } else {
            None
        };
        let original = draft
            .source
            .clone()
            .read()
            .map_err(|error| format!("Detail dictionary: {error}"))?;
        let original: [u8; 32] = Sha256::digest(original).into();
        if original != draft.original
            || self
                .game
                .asset_origin(&draft.path)
                .map_err(|error| error.to_string())?
                != Some(draft.origin.clone())
        {
            return Err("The winning detail dictionary changed. Open it again.".into());
        }
        draft
            .destination
            .verify()
            .map_err(|error| error.to_string())?;
        if let Some(stage) = stage {
            warning = stage.commit().map_err(|error| error.to_string())?.warning;
            let message = format!("saved {} · compile again to update details", draft.path);
            self.log(actor, message);
            self.view_serial += 1;
        }
        self.detail_dictionary.clear();
        Ok(DetailDictionarySave { changed, warning })
    }
}
