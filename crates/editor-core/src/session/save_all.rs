use std::path::Path;
use std::sync::Arc;

use compiler::instances::{SourceContext, SourceLocation};
use source_formats::fgd::Catalog;
use source_formats::file_publication::BoundDestination;

use super::Session;

/// The file of the open map, which the paths of its instances start from.
#[derive(Clone, Copy)]
pub(super) struct MapFile<'a> {
    pub(super) definitions: &'a Arc<Catalog>,
    pub(super) path: Option<&'a Path>,
    pub(super) claims: &'a crate::path_claims::Binding,
}

impl MapFile<'_> {
    fn verified(self) -> Result<BoundDestination, String> {
        let path = self
            .path
            .ok_or("The map needs Save as before its source can be verified")?;
        let source = self
            .claims
            .source
            .as_ref()
            .ok_or("The named map has no retained source identity; reopen or use Save as")?;
        let destination = source.destination();
        destination
            .verify()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(destination)
    }

    pub(super) fn instance_location(self) -> Result<SourceLocation, String> {
        if self.path.is_none() {
            return Err("Save the parent VMF before resolving instances".into());
        }
        let parent = self.verified()?;
        let location = SourceLocation::capture_with_definitions(
            parent.authored_path(),
            self.definitions.clone(),
        )
        .map_err(|error| error.to_string())?;
        parent
            .verify()
            .and_then(|()| location.verify_metadata())
            .map_err(|error| format!("Instance parent changed. Reopen or Save as. {error}"))?;
        Ok(location)
    }
}

impl Session {
    pub(crate) fn verify_named_save_source(&self) -> Result<(), String> {
        self.named_save_source().map(drop)
    }

    fn named_save_source(&self) -> Result<BoundDestination, String> {
        self.ensure_not_closing()?;
        self.map_file().verified()
    }

    pub(super) fn map_file(&self) -> MapFile<'_> {
        MapFile {
            definitions: &self.definitions,
            path: self.path.as_deref(),
            claims: &self.file_claims,
        }
    }

    pub(super) fn instance_location(&self) -> Result<SourceLocation, String> {
        if self.path.is_some() {
            self.ensure_not_closing()?;
        }
        self.map_file().instance_location()
    }

    pub(super) fn instance_source(
        &self,
        control: &compiler::Control,
    ) -> Result<SourceContext, String> {
        self.instance_location()?
            .hydrate(control)
            .map_err(|error| error.to_string())
    }
}
