use super::*;
use crate::lighting_origins::Binding;

pub fn verify_extracted_solid(
    original: &Solid,
    mut restored: Solid,
    compare_projections: bool,
) -> Result<(), String> {
    restored.id = original.id;
    restored.editor.clone_from(&original.editor);
    for (side, source) in restored.sides.iter_mut().zip(&original.sides) {
        side.id = source.id;
        if compare_projections {
            let actual = crate::map::native_side_projections(side, DVec3::ZERO)?;
            let expected = crate::map::native_side_projections(source, DVec3::ZERO)?;
            if !actual
                .into_iter()
                .flatten()
                .flatten()
                .map(f32::to_bits)
                .eq(expected.into_iter().flatten().flatten().map(f32::to_bits))
            {
                return Err(
                    "Serialized child changed native texture or lightmap projections".into(),
                );
            }
            side.u_axis.offset = source.u_axis.offset;
            side.v_axis.offset = source.v_axis.offset;
        }
    }
    if restored != *original {
        return Err("Serialized child changed planes, UVs, materials or face metadata".into());
    }
    Ok(())
}

struct Extraction<'a> {
    before: &'a PreparedInstances<'a>,
    after: &'a PreparedInstances<'a>,
    wrapper: u32,
    file: &'a str,
    control: &'a Control,
}

impl Extraction<'_> {
    fn wrapped(&self, source: &SourceOrigin) -> bool {
        source
            .occurrence
            .steps()
            .next()
            .is_some_and(|step| step.helper == self.wrapper && step.file == self.file)
    }

    fn identity(
        &self,
        kind: &str,
        before: u32,
        after: u32,
        order_error: &str,
    ) -> Result<(), String> {
        self.control.checkpoint()?;
        let original = self.before.provenance.get(&format!("{kind}:{before}"));
        let candidate = self.after.provenance.get(&format!("{kind}:{after}"));
        let same = match (original, candidate) {
            (None, None) => before == after,
            (None, Some(candidate)) => {
                self.wrapped(candidate)
                    && candidate.occurrence.steps().count() == 1
                    && candidate.legacy.2 == before
            }
            (Some(original), Some(candidate)) => {
                let skip = usize::from(self.wrapped(candidate));
                candidate.legacy.2 == original.legacy.2
                    && candidate.legacy.3 == original.legacy.3
                    && candidate
                        .occurrence
                        .steps()
                        .skip(skip)
                        .eq(original.occurrence.steps())
            }
            _ => false,
        };
        if !same {
            return Err(order_error.into());
        }
        Ok(())
    }

    fn solid(
        &self,
        before: &Solid,
        after: &Solid,
        sides: &mut BTreeMap<u32, u32>,
        compare_projections: bool,
    ) -> Result<(), String> {
        self.identity(
            "solid",
            before.id,
            after.id,
            "Extraction changes compiler brush order",
        )?;
        if before.sides.len() != after.sides.len() {
            return Err("Extraction changes compiler face count".into());
        }
        for (before, after) in before.sides.iter().zip(&after.sides) {
            self.identity(
                "side",
                before.id,
                after.id,
                "Extraction changes compiler face order",
            )?;
            sides.insert(after.id, before.id);
        }
        if before != after
            || (compare_projections
                && self
                    .after
                    .provenance
                    .contains_key(&format!("solid:{}", after.id)))
        {
            verify_extracted_solid(before, after.clone(), compare_projections)?;
        }
        Ok(())
    }

    fn entity(
        &self,
        before: &Entity,
        after: &Entity,
        entities: &BTreeMap<u32, u32>,
        sides: &BTreeMap<u32, u32>,
        work: &mut usize,
    ) -> Result<(), String> {
        self.control.checkpoint()?;
        let expanded = self.after.provenance.get(&format!("entity:{}", after.id));
        if expanded.is_none() && before == after {
            return Ok(());
        }
        let newly_expanded = expanded
            .is_some_and(|source| self.wrapped(source) && source.occurrence.steps().count() == 1);
        let mut original = before.properties.clone();
        let mut candidate = after.properties.clone();
        if newly_expanded && map_core::brush::is_detail(before) {
            original.remove("classname");
            candidate.remove("classname");
            if before.origin() == after.origin() {
                original.remove("origin");
                candidate.remove("origin");
            }
        }
        if expanded.is_some()
            && let Some(value) = remap_collapsed_entity_sides(after, sides, work, self.control)?
        {
            candidate.set("sides", value);
        }
        if original != candidate
            || before.connections != after.connections
            || before.extra != after.extra
        {
            return Err(format!(
                "Extraction changes expanded properties, pose or names on entity {} ({})",
                before.id,
                before.classname().unwrap_or("unknown class")
            ));
        }
        let binding =
            |prepared: &PreparedInstances<'_>, id| prepared.static_prop_bindings.get(&id).copied();
        let matches = match (
            binding(self.before, before.id),
            binding(self.after, after.id),
        ) {
            (None, None) => true,
            (Some(Binding::Helper(before)), Some(Binding::Helper(after))) => {
                entities.get(&after) == Some(&before)
            }
            _ => false,
        };
        if !matches {
            return Err(
                "Extraction cannot preserve the child static prop's lighting-origin binding".into(),
            );
        }
        Ok(())
    }
}

impl PreparedInstances<'_> {
    pub fn extraction_dependencies(
        &self,
        staged_file: &str,
        destination: &str,
    ) -> Result<DependencyGuard, String> {
        self.occurrence_budget
            .with_additional_bytes(destination.len().saturating_sub(staged_file.len()))?;
        self.dependencies()
            .cloned()
            .ok_or_else(|| "Staged instance dependencies are missing".into())
    }
}

pub fn equivalent_extraction(
    before: &PreparedInstances<'_>,
    after: &PreparedInstances<'_>,
    wrapper: u32,
    file: &str,
    control: &Control,
) -> Result<(), String> {
    before.compilation_vmf()?;
    after.compilation_vmf()?;
    let before_files = &before
        .dependencies
        .as_ref()
        .ok_or("Original instance dependencies are missing")?
        .files;
    let after_files = &after
        .dependencies
        .as_ref()
        .ok_or("Staged instance dependencies are missing")?
        .files;
    if !after_files
        .iter()
        .filter(|(path, _)| path != file)
        .eq(before_files)
    {
        return Err("Instance dependencies changed during extraction preparation".into());
    }
    let extraction = Extraction {
        before,
        after,
        wrapper,
        file,
        control,
    };
    let mut sides = BTreeMap::new();
    let original_world = before
        .vmf()
        .world
        .solids
        .iter()
        .filter(|solid| !solid.hidden);
    let candidate_world = after
        .vmf()
        .world
        .solids
        .iter()
        .filter(|solid| !solid.hidden);
    for (original, candidate) in ordered_pairs(original_world, candidate_world)? {
        extraction.solid(original, candidate, &mut sides, true)?;
    }
    let mut entities = BTreeMap::new();
    for brushes in [true, false] {
        let in_order = |entity: &&Entity| {
            !entity.hidden
                && if brushes {
                    entity.solids.iter().any(|solid| !solid.hidden)
                } else {
                    !map_core::brush::is_detail(entity)
                }
        };
        let original = before.vmf().entities.iter().filter(in_order);
        let candidate = after.vmf().entities.iter().filter(in_order);
        for (original, candidate) in ordered_pairs(original, candidate)? {
            extraction.identity(
                "entity",
                original.id,
                candidate.id,
                "Extraction changes compiler entity or detail order",
            )?;
            entities.insert(candidate.id, original.id);
            if !brushes {
                continue;
            }
            let original_solids = original.solids.iter().filter(|solid| !solid.hidden);
            let candidate_solids = candidate.solids.iter().filter(|solid| !solid.hidden);
            for (original_solid, candidate_solid) in
                ordered_pairs(original_solids, candidate_solids)?
            {
                extraction.solid(
                    original_solid,
                    candidate_solid,
                    &mut sides,
                    map_core::brush::is_detail(original),
                )?;
            }
        }
    }
    let originals = before
        .vmf()
        .entities
        .iter()
        .map(|entity| (entity.id, entity))
        .collect::<BTreeMap<_, _>>();
    let mut work = 0;
    for candidate in &after.vmf().entities {
        if let Some(id) = entities.get(&candidate.id) {
            extraction.entity(originals[id], candidate, &entities, &sides, &mut work)?;
        }
    }
    Ok(())
}

fn ordered_pairs<'a, T: 'a>(
    original: impl Iterator<Item = &'a T> + Clone,
    candidate: impl Iterator<Item = &'a T> + Clone,
) -> Result<impl Iterator<Item = (&'a T, &'a T)>, String> {
    if original.clone().count() != candidate.clone().count() {
        return Err("Extraction changes compiler object counts".into());
    }
    Ok(original.zip(candidate))
}
