use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use compiler::instances::{self, DependencyGuard, SourceLocation};
use map_core::{Document, ObjectId};
use source_formats::gamefs::GameFs;

use super::{Session, bounded, edit};

pub(in crate::session) struct RopeInstances {
    pub dependencies: DependencyGuard,
    location: SourceLocation,
    preview: Option<Arc<edit::Preview>>,
    brush_texture_shadows: bool,
    visible: BTreeSet<u32>,
}

impl Session {
    pub(in crate::session) fn rope_instance_serial(&self) -> Option<u64> {
        self.instance_contents
            .ready
            .as_ref()
            .filter(|ready| self.view.instance_contents && !ready.owners.is_empty())
            .map(|_| self.instance_contents_serial())
    }

    pub(in crate::session) fn rope_instances(&self) -> Result<Option<Box<RopeInstances>>, String> {
        if self.rope_instance_serial().is_none() || self.instance_contents_suppression().is_some() {
            return Ok(None);
        }
        let ready = self
            .current_instance_contents()
            .ok_or("Reload instance contents before preparing ropes")?;
        if ready.point_budget.models > 0
            && let Err(error) = &self.prepare_instance_models(ready).result
        {
            return Err(format!(
                "Instance contents unavailable for rope preview: {error}"
            ));
        }
        Ok(Some(Box::new(RopeInstances {
            dependencies: ready
                .dependencies
                .clone()
                .ok_or("Instance sources are unavailable")?,
            location: self.instance_location()?,
            preview: self.instance_contents.preview.clone(),
            brush_texture_shadows: ready.key.brush_texture_shadows,
            visible: self.visible_instance_owners(ready),
        })))
    }

    pub(in crate::session) fn rope_instance_targets(&self) -> impl Iterator<Item = &str> {
        self.instance_contents
            .ready
            .iter()
            .filter(|_| self.view.instance_contents)
            .flat_map(|ready| ready.points.iter())
            .filter(|point| render::ropes::is_rope(&point.entity))
            .flat_map(|point| point.entity.properties.get_all("NextKey"))
    }
}

impl RopeInstances {
    pub(in crate::session) fn expand(
        &self,
        document: &mut Document,
        included: &mut HashSet<ObjectId>,
        game: &GameFs,
        control: &compiler::Control,
    ) -> Result<BTreeMap<u32, u32>, String> {
        let materials = instances::PreviewMaterials {
            game,
            brush_texture_shadows: self.brush_texture_shadows,
        };
        let mut report = compiler::Report::default();
        let prepared = if let Some(edit) = &self.preview {
            self.dependencies.preview_child(
                document.vmf(),
                &edit.file,
                &edit.text,
                materials,
                control,
                &mut report,
            )?
        } else {
            self.dependencies
                .verify(control)
                .map_err(|error| bounded(&error.to_string()))?;
            let source = self
                .location
                .clone()
                .hydrate(control)
                .map_err(|error| bounded(&error.to_string()))?;
            instances::resolve_for_preview(
                document.vmf(),
                Some(&source),
                materials,
                control,
                &mut report,
            )
            .map_err(|error| bounded(&error.message))?
        };
        let mut owners = BTreeMap::new();
        for entity in &prepared.vmf().entities {
            control.checkpoint()?;
            if let Some(owner) = prepared.root_entity(entity.id) {
                owners.insert(entity.id, owner);
                if self.visible.contains(&owner) {
                    included.insert(ObjectId::Entity(entity.id));
                }
            }
        }
        self.dependencies
            .verify_metadata()
            .map_err(|error| bounded(&error.to_string()))?;
        *document = Document::new(prepared.into_vmf());
        Ok(owners)
    }
}
