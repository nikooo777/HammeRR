use std::sync::Arc;

use compiler::instances::{self, OccurrencePath, PreparedInstances};
use source_formats::vmf::Entity;

use super::{AUXILIARY_BYTES, Presentation};

const SOURCE_BUDGET: usize = render::references::MAX_CPU_BYTES - AUXILIARY_BYTES;
const BUDGET_ERROR: &str = "Instance lights and targets exceed the shared 64 MiB CPU budget";

pub(in crate::session) struct Source {
    pub owner: u32,
    pub entity: Entity,
    child: u32,
    occurrence: Arc<OccurrencePath>,
}

impl Source {
    pub(in crate::session) fn diagnostic(&self, error: &str) -> String {
        format!(
            "Instance {} child {}: {error} · {}",
            self.owner,
            self.child,
            self.occurrence.label()
        )
    }
}

pub(super) fn sources(
    prepared: &PreparedInstances<'_>,
    control: &compiler::Control,
    prop_bytes: usize,
) -> Result<(Arc<[Source]>, usize), String> {
    let count = prepared.stats().map_or(0, |stats| {
        stats.point_lights + stats.spot_lights + stats.environment_lights + stats.spotlight_targets
    });
    if count == 0 {
        return Ok((Arc::default(), prop_bytes));
    }
    if count > instances::MAX_OBJECTS {
        return Err("Instance light and target count exceeds the object limit".into());
    }
    // Retained props already account for the shared occurrence paths.
    let mut bytes = prop_bytes
        .max(prepared.occurrence_bytes())
        .checked_add(count * size_of::<Source>())
        .filter(|bytes| *bytes <= SOURCE_BUDGET)
        .ok_or(BUDGET_ERROR)?;
    let mut sources = Vec::new();
    sources
        .try_reserve_exact(count)
        .map_err(|error| error.to_string())?;
    for entity in &prepared.vmf().entities {
        control.checkpoint()?;
        let Some(class @ ("light" | "light_spot" | "light_environment" | "info_target")) =
            entity.classname()
        else {
            continue;
        };
        let Some((owner, _, child)) = prepared.entity_origin(entity.id) else {
            continue;
        };
        if entity.hidden || sources.len() == count {
            return Err("Prepared instance lights and targets do not match the expansion".into());
        }
        let occurrence = prepared
            .entity_occurrence(entity.id)
            .ok_or("Instance light or target occurrence is missing")?;
        let mut copy = Entity::new(entity.id, class);
        copy.properties = entity.properties.clone();
        bytes = copy
            .properties
            .0
            .iter()
            .try_fold(
                bytes + copy.properties.0.capacity() * size_of::<(String, String)>(),
                |bytes, (key, value)| {
                    bytes
                        .checked_add(key.capacity())?
                        .checked_add(value.capacity())
                },
            )
            .filter(|bytes| *bytes <= SOURCE_BUDGET)
            .ok_or(BUDGET_ERROR)?;
        sources.push(Source {
            owner,
            entity: copy,
            child,
            occurrence: occurrence.clone(),
        });
    }
    if sources.len() != count {
        return Err("Prepared instance lights or spotlight targets are missing".into());
    }
    Ok((sources.into(), bytes))
}

impl Presentation {
    pub(in crate::session) fn light_sources(&self) -> impl Iterator<Item = &Source> + Clone {
        self.lights
            .iter()
            .filter(|source| self.owners.contains(&source.owner))
    }
}
