use source_formats::file_publication::BoundDestination;

use super::Session;

impl Session {
    pub(crate) fn verify_named_save_source(&self) -> Result<(), String> {
        self.named_save_source().map(drop)
    }

    fn named_save_source(&self) -> Result<BoundDestination, String> {
        self.ensure_not_closing()?;
        let path = self
            .path
            .as_ref()
            .ok_or("The map needs Save as before its source can be verified")?;
        let source = self
            .file_claims
            .source
            .as_ref()
            .ok_or("The named map has no retained source identity; reopen or use Save as")?;
        let destination = source.destination();
        destination
            .verify()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(destination)
    }

    pub(super) fn instance_location(&self) -> Result<compiler::instances::SourceLocation, String> {
        if self.path.is_none() {
            return Err("Save the parent VMF before resolving instances".into());
        }
        let parent = self.named_save_source()?;
        let location = compiler::instances::SourceLocation::capture(parent.authored_path())
            .map_err(|error| error.to_string())?;
        parent
            .verify()
            .and_then(|()| location.verify_metadata())
            .map_err(|error| format!("Instance parent changed. Reopen or Save as. {error}"))?;
        Ok(location)
    }

    pub(super) fn instance_source(
        &self,
        control: &compiler::Control,
    ) -> Result<compiler::instances::SourceContext, String> {
        self.instance_location()?
            .hydrate(control)
            .map_err(|error| error.to_string())
    }
}
