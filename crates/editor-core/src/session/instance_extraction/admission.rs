use super::*;
use map_core::{context, measurements, partition_metadata};
use source_formats::vmf::{Properties, Solid};

fn solid(solid: &Solid, world: bool) -> Result<(), String> {
    map_core::liquid::validate_brush_metadata(solid, world)?;
    if solid.hidden {
        return Err("Hidden selected brushes cannot be extracted".into());
    }
    if solid.sides.len() > instances::MAX_BRUSH_SIDES
        || solid.sides.iter().any(|side| {
            side.material.len() > instances::MAX_FIELD_BYTES || side.displacement.is_some()
        })
    {
        return Err(
            "Selected brush exceeds supported bounded ordinary face/metadata admission".into(),
        );
    }
    metadata::editor(solid.editor.as_ref(), false)
}

pub(super) fn plan(session: &Session, file: &str, pivot_choice: Pivot) -> Result<Plan, String> {
    let vmf = session.document.vmf();
    vmf.validate_ids().map_err(|error| error.to_string())?;
    if vmf.object_ids().take(instances::MAX_OBJECTS + 1).count() > instances::MAX_OBJECTS
        || vmf.side_ids().take(instances::MAX_SIDES + 1).count() > instances::MAX_SIDES
    {
        return Err("Source exceeds bounded instance object/side limits".into());
    }
    if session.face_mode || !session.face_selection.is_empty() {
        return Err(
            "Use Objects mode and select complete world brushes, func_detail owners or instance references".into(),
        );
    }
    if session.selection.is_empty() || session.selection.len() > MAX_OBJECTS {
        return Err("Select 1–64 complete world brushes, ordinary func_detail owners or instance references".into());
    }
    session.require_root_objects(&session.selected_ids())?;
    let has_references = instances::requires_source(vmf);
    let prepared = if has_references {
        None
    } else {
        Some(
            instances::resolve(
                vmf,
                None,
                &Control::default(),
                &mut compiler::Report::default(),
            )
            .map_err(|error| error.message)?,
        )
    };
    let vmf = prepared
        .as_ref()
        .map_or(vmf, instances::PreparedInstances::vmf);
    metadata_budget(&vmf.extra, 0, &mut (0, 0))?;
    let context = session
        .document
        .context()
        .map_err(|error| error.to_string())?;
    let measurements = measurements::Measurements::parse(vmf)?;
    measurements.validate()?;
    let partitions = partition_metadata::Metadata::parse(vmf)?;
    partitions.validate()?;
    let free_partitions = map_core::free_partition_metadata::Metadata::parse(vmf)?;
    free_partitions.validate()?;
    super::super::components::require_known_face_topology_metadata(vmf)?;
    map_core::compile_region::active(vmf).map_err(|error| error.to_string())?;
    if !context.extra.is_empty()
        || context.notes.values().any(|note| !note.extra.is_empty())
        || !partitions.extra.is_empty()
        || partitions
            .entries
            .values()
            .any(|intent| !intent.extra.is_empty())
        || !free_partitions.extra.is_empty()
        || free_partitions
            .entries
            .values()
            .any(|intent| !intent.extra.is_empty())
    {
        return Err("Unknown context or partition extension metadata cannot be proven independent of the selection".into());
    }
    let mut child = Document::empty().into_vmf();
    child.version_info = None;
    child.view_settings = None;
    child.world.id = vmf.world.id;
    child.world.properties = Properties::default();
    child.world.properties.set("classname", "worldspawn");
    let mut removed = BTreeSet::new();
    let mut side_ids = BTreeSet::new();
    let mut selected = Vec::new();
    let mut brush_count = 0usize;
    let mut side_count = 0usize;
    let mut world_selected = false;
    for brush in &vmf.world.solids {
        if session.selection.contains(&ObjectId::Solid(brush.id)) {
            world_selected = true;
            solid(brush, true)?;
            side_count += brush.sides.len();
            if side_count > MAX_SIDES {
                return Err("Extraction exceeds 2048 sides".into());
            }
            brush_count += 1;
            if brush_count > MAX_BRUSHES {
                return Err("Extraction exceeds 256 brushes".into());
            }
            child.world.solids.push(brush.clone());
            selected.push(ObjectId::Solid(brush.id));
        } else if world_selected && !brush.hidden && !has_references {
            return Err("Selected world brushes must form the visible world-brush suffix to preserve compiler plane order".into());
        }
    }
    let mut detail_selected = false;
    let mut reference_ids = Vec::new();
    for entity in &vmf.entities {
        if !session.selection.contains(&ObjectId::Entity(entity.id)) {
            if detail_selected
                && !has_references
                && !entity.hidden
                && entity.solids.iter().any(|solid| !solid.hidden)
            {
                return Err("Selected detail owners must follow all retained visible brush entities to preserve compiler plane order".into());
            }
            continue;
        }
        if !entity.hidden && is_reference(entity) {
            instances::helper_admission(entity)
                .map_err(|error| format!("Instance {}: {error}", entity.id))?;
            metadata::editor(entity.editor.as_ref(), false)?;
            child.entities.push(entity.clone());
            selected.push(ObjectId::Entity(entity.id));
            reference_ids.push(entity.id);
            continue;
        }
        if entity.hidden || !map_core::brush::is_detail(entity) || entity.solids.is_empty() {
            return Err(
                "Only visible world brushes, whole ordinary func_detail owners and whole instance references can be extracted"
                    .into(),
            );
        }
        if !entity.extra.is_empty()
            || entity
                .connections
                .as_ref()
                .is_some_and(|connections| !connections.is_empty())
            || entity.properties.0.len() > 6
            || entity.properties.iter().any(|(key, value)| {
                !["classname", "origin", "angles", "mindxlevel", "maxdxlevel"]
                    .iter()
                    .any(|allowed| key.eq_ignore_ascii_case(allowed))
                    || value.len() > instances::MAX_FIELD_BYTES
            })
        {
            return Err("Selected detail owner has unsupported properties or metadata".into());
        }
        brush_count = brush_count
            .checked_add(entity.solids.len())
            .ok_or("Brush count overflow")?;
        if brush_count > MAX_BRUSHES {
            return Err("Extraction exceeds 256 brushes".into());
        }
        detail_selected = true;
        metadata::editor(entity.editor.as_ref(), false)?;
        for brush in &entity.solids {
            solid(brush, false)?;
            side_count += brush.sides.len();
            if side_count > MAX_SIDES {
                return Err("Extraction exceeds 2048 sides".into());
            }
        }
        child.entities.push(entity.clone());
        selected.push(ObjectId::Entity(entity.id));
    }
    if selected.len() != session.selection.len() {
        return Err(
            "Selection contains an owned brush, missing object or unsupported entity".into(),
        );
    }
    if !reference_ids.is_empty() {
        let catalog = map_core::references::CollapseCatalog::capture(&session.definitions)?;
        if map_core::references::has_incoming_checked(
            &session.document,
            &catalog,
            &reference_ids,
            &mut || Ok(()),
        )? {
            return Err("Selected instance reference has an inbound entity binding".into());
        }
    }
    let ordering = has_references
        .then(|| instances::extraction_order(vmf, &mut child))
        .transpose()?;
    let world_brushes = child.world.solids.len();
    let detail_brushes = child
        .entities
        .iter()
        .map(|entity| entity.solids.len())
        .sum::<usize>();
    if world_brushes + detail_brushes > MAX_BRUSHES {
        return Err("Extraction exceeds 256 brushes".into());
    }
    for id in &selected {
        removed.insert(match id {
            ObjectId::Solid(id) | ObjectId::Entity(id) => *id,
        });
    }
    for brush in child.solids() {
        removed.insert(brush.id);
        if brush.sides.len() > instances::MAX_BRUSH_SIDES {
            return Err("Extraction brush exceeds 128 sides".into());
        }
        side_ids.extend(brush.sides.iter().map(|side| side.id));
    }
    if side_ids.len() > MAX_SIDES {
        return Err("Extraction exceeds 2048 sides".into());
    }
    let metadata = metadata::Migration::prepare(&session.document, &mut child)?;
    measurements.validate_retained_references(&removed, &side_ids)?;
    if partitions
        .entries
        .keys()
        .any(|(solid, _)| removed.contains(solid))
    {
        return Err("Selected brushes have partition intent; extraction cannot preserve it".into());
    }
    if free_partitions
        .entries
        .keys()
        .any(|(solid, _)| removed.contains(solid))
    {
        return Err(
            "Selected brushes have free-cut intent; materialize it before extraction".into(),
        );
    }
    super::super::components::require_unbound_side_references(session, &side_ids)?;
    let added = 1usize + world_brushes + 2 * detail_brushes;
    let retained = vmf
        .object_ids()
        .count()
        .checked_sub(removed.len() + child.world.groups.len())
        .ok_or("Object count underflow")?;
    if retained
        .checked_add(added)
        .is_none_or(|count| count > instances::MAX_OBJECTS)
        || vmf.side_ids().count() > instances::MAX_SIDES
    {
        return Err("Prospective instance expansion exceeds combined object or side limits".into());
    }
    if let Some(class) = session.definitions.class("func_instance")
        && (class.properties.len() > 128
            || class.properties.iter().any(|property| {
                property.name.len() > instances::MAX_FIELD_BYTES
                    || property
                        .default
                        .as_ref()
                        .is_some_and(|value| value.len() > instances::MAX_FIELD_BYTES)
                    || property.choices.len() > 128
                    || property
                        .choices
                        .iter()
                        .any(|choice| choice.value.len() > instances::MAX_FIELD_BYTES)
            }))
    {
        return Err("Instance definition defaults exceed the extraction helper budget".into());
    }
    let pivot = match pivot_choice {
        Pivot::WorldOrigin => DVec3::ZERO,
        Pivot::SelectionCentre => session.selection_pivot(&selected)?,
        Pivot::Custom(point) => point,
    };
    if !pivot.is_finite() {
        return Err("Extraction pivot requires finite X, Y and Z coordinates".into());
    }
    let (classname, properties) = session.entity_properties(
        "func_instance",
        ClassKind::Point,
        BTreeMap::from([
            ("file".into(), file.into()),
            ("origin".into(), source_formats::vmf::format_vec3(pivot)),
            ("angles".into(), "0 0 0".into()),
            ("fixup_style".into(), "2".into()),
        ]),
    )?;
    let mut helper = Entity::new(0, &classname);
    for (key, value) in properties {
        helper.properties.set(key, value);
    }
    if helper.properties.iter().any(|(key, value)| {
        key.to_ascii_lowercase().starts_with("replace") && !value.trim().is_empty()
    }) {
        return Err("Instance extraction does not support nonempty replacement defaults; author light or prop bindings on an ordinary instance reference".into());
    }
    instances::helper_admission(&helper)?;
    let mut allocator_metadata = Vec::new();
    if !has_references {
        allocator_metadata.extend(
            vmf.extra
                .iter()
                .filter(|node| node.key == measurements::KEY)
                .cloned(),
        );
        if context::has_storage(vmf) {
            allocator_metadata.push(context.to_node());
        }
    }
    let allocator_bytes = allocator_metadata.capacity()
        * std::mem::size_of::<source_formats::keyvalues::Node>()
        + allocator_metadata.iter().map(node_bytes).sum::<usize>();
    let source_bytes = if has_references {
        0
    } else {
        (world_brushes + detail_brushes) * std::mem::size_of::<(Solid, bool)>()
            + child.solids().map(solid_bytes).sum::<usize>()
    };
    let ordering_bytes = ordering
        .as_ref()
        .map_or(Ok(0), instances::ExtractionOrder::allocation_bytes)?;
    let remaining = MAX_PLAN_BYTES
        .checked_sub(
            plan_bytes(&child, &helper, selected.capacity())
                + metadata.bytes(&child)
                + allocator_bytes
                + source_bytes
                + ordering_bytes,
        )
        .ok_or("Extraction retained plan exceeds 16 MiB")?;
    let parent = if has_references {
        map_core::references::admit_snapshot_storage(vmf, remaining, &mut || Ok(())).map_err(
            |error| format!("Cannot prepare extraction with existing references: {error}"),
        )?;
        Some(Box::new(session.document.preview_snapshot_uncached()))
    } else {
        None
    };
    let mut originals = Vec::new();
    if parent.is_none() {
        originals.reserve_exact(world_brushes + detail_brushes);
        originals.extend(
            child
                .world
                .solids
                .iter()
                .cloned()
                .map(|solid| (solid, false)),
        );
        originals.extend(
            child
                .entities
                .iter()
                .flat_map(|entity| entity.solids.iter().cloned().map(|solid| (solid, true))),
        );
    }
    Ok(Plan {
        child,
        originals,
        pivot,
        pivot_mode: pivot_choice.mode(),
        helper,
        selected,
        world_brushes,
        detail_brushes,
        sides: side_ids.len(),
        allocator_metadata,
        metadata,
        parent,
        ordering,
        references: reference_ids.len(),
    })
}

pub(super) fn properties_bytes(properties: &Properties) -> usize {
    properties.0.capacity() * std::mem::size_of::<(String, String)>()
        + properties
            .0
            .iter()
            .map(|(key, value)| key.capacity() + value.capacity())
            .sum::<usize>()
}

fn solid_bytes(solid: &Solid) -> usize {
    solid.sides.capacity() * std::mem::size_of::<source_formats::vmf::Side>()
        + solid
            .sides
            .iter()
            .map(|side| {
                side.material.capacity()
                    + side.extra.capacity() * std::mem::size_of::<source_formats::keyvalues::Node>()
                    + side.extra.iter().map(node_bytes).sum::<usize>()
            })
            .sum::<usize>()
        + properties_bytes(&solid.extra_properties)
        + solid.editor.as_ref().map_or(0, properties_bytes)
}

fn plan_bytes(child: &Vmf, helper: &Entity, selected_capacity: usize) -> usize {
    std::mem::size_of::<Plan>()
        + selected_capacity * std::mem::size_of::<ObjectId>()
        + child.world.solids.capacity() * std::mem::size_of::<Solid>()
        + properties_bytes(&child.world.properties)
        + child.world.solids.iter().map(solid_bytes).sum::<usize>()
        + child.entities.capacity() * std::mem::size_of::<Entity>()
        + child
            .entities
            .iter()
            .map(|entity| {
                properties_bytes(&entity.properties)
                    + entity.editor.as_ref().map_or(0, properties_bytes)
                    + entity.solids.capacity() * std::mem::size_of::<Solid>()
                    + entity.solids.iter().map(solid_bytes).sum::<usize>()
            })
            .sum::<usize>()
        + std::mem::size_of::<Entity>()
        + properties_bytes(&helper.properties)
}

fn node_bytes(node: &source_formats::keyvalues::Node) -> usize {
    node.key.capacity()
        + match &node.value {
            source_formats::keyvalues::Value::String(value) => value.capacity(),
            source_formats::keyvalues::Value::Block(children) => {
                children.capacity() * std::mem::size_of::<source_formats::keyvalues::Node>()
                    + children.iter().map(node_bytes).sum::<usize>()
            }
        }
}

fn metadata_budget(
    nodes: &[source_formats::keyvalues::Node],
    depth: usize,
    budget: &mut (usize, usize),
) -> Result<(), String> {
    if depth > 64 {
        return Err("Extraction metadata exceeds 64 levels".into());
    }
    for node in nodes {
        budget.0 += 1;
        budget.1 = budget
            .1
            .checked_add(
                std::mem::size_of::<source_formats::keyvalues::Node>()
                    + node.key.len()
                    + node.as_str().map_or(0, str::len),
            )
            .ok_or("Extraction metadata size overflow")?;
        if budget.0 > 32768 || budget.1 > 8 * 1024 * 1024 {
            return Err("Extraction metadata exceeds 32,768 nodes or 8 MiB".into());
        }
        if let Some(children) = node.children() {
            metadata_budget(children, depth + 1, budget)?;
        }
    }
    Ok(())
}
