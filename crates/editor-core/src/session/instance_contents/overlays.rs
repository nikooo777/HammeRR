use compiler::instances::{self, PreparedInstances};
use render::references::{self, Overlay};

use super::AUXILIARY_BYTES;

pub(super) fn sources(
    prepared: &PreparedInstances<'_>,
    control: &compiler::Control,
    mut bytes: usize,
) -> Result<(Vec<Overlay>, usize), String> {
    const LIMIT: usize = references::MAX_CPU_BYTES - AUXILIARY_BYTES;
    const ERROR: &str = "Instance overlays exceed the shared 64 MiB CPU budget";
    let count = prepared.stats().map_or(0, |stats| stats.overlays);
    if count == 0 {
        return Ok((Vec::new(), bytes));
    }
    if count > instances::MAX_OBJECTS {
        return Err("Instance overlay count exceeds the object limit".into());
    }
    if count * size_of::<Overlay>() > LIMIT.saturating_sub(bytes) {
        return Err(ERROR.into());
    }
    let mut overlays = Vec::new();
    overlays
        .try_reserve_exact(count)
        .map_err(|error| error.to_string())?;
    bytes = bytes
        .checked_add(overlays.capacity() * size_of::<Overlay>())
        .filter(|&total| total <= LIMIT)
        .ok_or(ERROR)?;
    for entity in &prepared.vmf().entities {
        control.checkpoint()?;
        if !entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("info_overlay"))
        {
            continue;
        }
        let Some((owner, _, child)) = prepared.entity_origin(entity.id) else {
            continue;
        };
        if entity.hidden || overlays.len() == count {
            return Err("Prepared instance overlays do not match the expansion".into());
        }
        let occurrence = prepared
            .entity_occurrence(entity.id)
            .ok_or("Instance overlay occurrence is missing")?;
        let label = format!("Child overlay {child} · {}", occurrence.label());
        let definition =
            map_core::overlay::parse(entity).map_err(|error| format!("{label}: {error}"))?;
        if definition
            .sides
            .iter()
            .any(|&side| prepared.face_occurrence(side) != Some(occurrence))
        {
            return Err(format!("{label}: target outside the overlay's placement"));
        }
        bytes = bytes
            .checked_add(label.capacity())
            .and_then(|bytes| bytes.checked_add(definition.options.material.capacity()))
            .and_then(|bytes| bytes.checked_add(definition.sides.capacity() * size_of::<u32>()))
            .filter(|&total| total <= LIMIT)
            .ok_or(ERROR)?;
        overlays.push(Overlay {
            owner,
            label,
            definition,
        });
    }
    if overlays.len() != count {
        return Err("Prepared instance overlays are missing".into());
    }
    Ok((overlays, bytes))
}
