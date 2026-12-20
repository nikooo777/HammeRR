use std::collections::BTreeSet;

use map_core::texture_atlas::regions::{KEY, Regions};
use map_core::{ObjectId, context};
use source_formats::vmf::Vmf;

pub(super) fn admit(child: &Vmf) -> Result<(), String> {
    admit_context(child)?;
    if child.extra.iter().any(|node| {
        node.key != KEY
            && node.key != context::METADATA_KEY
            && node.key != map_core::color_palette::KEY
            && node.key != map_core::visibility_profiles::KEY
            && node.key != map_core::reference_images::KEY
            && !node.key.eq_ignore_ascii_case("cordons")
    }) {
        return Err("Instance child has unknown or compiler-owned map metadata".into());
    }
    Regions::parse(child)
        .map_err(|error| format!("Instance child atlas region metadata: {error}"))?;
    map_core::reference_images::Metadata::parse(child)
        .map_err(|error| format!("Instance child reference image metadata: {error}"))?;
    map_core::color_palette::Metadata::parse(child)
        .map_err(|error| format!("Instance child color palette metadata: {error}"))?;
    map_core::visibility_profiles::Metadata::parse(child)
        .map_err(|error| format!("Instance child visibility profile metadata: {error}"))?;
    Ok(())
}

fn admit_context(child: &Vmf) -> Result<(), String> {
    if !context::has_storage(child) {
        return Ok(());
    }
    let metadata = context::Metadata::parse(child)
        .map_err(|error| format!("Instance child design context: {error}"))?;
    if !metadata.extra.is_empty() {
        return Err("Instance child design context has opaque extensions".into());
    }
    let objects = child
        .solids()
        .map(|solid| ObjectId::Solid(solid.id))
        .chain(
            child
                .entities
                .iter()
                .map(|entity| ObjectId::Entity(entity.id)),
        )
        .collect::<BTreeSet<_>>();
    for (scope, note) in metadata.notes {
        if !note.extra.is_empty() {
            return Err(format!("Instance child note {scope} has opaque extensions"));
        }
        if let context::Scope::Object(id) = scope
            && !objects.contains(&id)
        {
            return Err(format!(
                "Instance child note {scope} has a missing attachment"
            ));
        }
    }
    Ok(())
}
