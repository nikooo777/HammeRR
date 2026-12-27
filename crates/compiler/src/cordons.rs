use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use map_core::{
    BrushGeometry, Document, EditError, ObjectId,
    brush::is_detail,
    clip::MAX_TERRAIN_SOURCES,
    compile_region::{self, Bounds, MAX_GENERATED_TERRAIN_PATCHES, Scope},
    edit, overlay,
    overlay_projection::Frame,
};
use serde::Serialize;
use serde_json::{Value, json};
use source_formats::{
    bsp::{contents, surf},
    gamefs::GameFs,
    vmf::{Entity, Solid, Vmf},
};

use crate::{Control, Diagnostic, Report, map::origins, materials::Materials};

pub(crate) mod liquid;
mod terrain;

const MAX_OBJECTS: usize = 16_384;
const MAX_SIDES: usize = 65_536;
const MAX_SIDES_PER_BRUSH: usize = 128;
const SHELL_MATERIAL: &str = "tools/toolsblack";
const BOUNDARY_LIGHTMAP_SCALE: u32 = 256;

#[derive(Clone, Debug, Serialize)]
pub struct RegionSummary {
    #[serde(flatten, serialize_with = "serialize_scope")]
    scope: Scope,
    pub shell_thickness: f64,
    pub boundary_material: String,
    pub included: Vec<String>,
    pub omitted: Vec<String>,
    pub generated_brushes: Vec<u32>,
}

pub fn region_bounds(boxes: &[Bounds]) -> Value {
    let corners =
        |bounds: &Bounds| json!({"mins": bounds.mins.to_array(), "maxs": bounds.maxs.to_array()});
    match boxes {
        [only] => corners(only),
        boxes => json!({"boxes": boxes.iter().map(corners).collect::<Vec<_>>()}),
    }
}

fn serialize_scope<S: serde::Serializer>(scope: &Scope, serializer: S) -> Result<S::Ok, S::Error> {
    region_bounds(scope.boxes()).serialize(serializer)
}

impl RegionSummary {
    pub(super) fn validate_shell(
        &self,
        map: &crate::map::Map,
        control: &Control,
    ) -> Result<(), String> {
        let mut expected = self
            .generated_brushes
            .iter()
            .copied()
            .zip(self.scope.shell())
            .collect::<BTreeMap<_, _>>();
        let mut poses =
            crate::brush_model_pose::ModelPoses::for_map(map, &mut |_| control.checkpoint())?;
        for brush in &map.brushes {
            control.checkpoint()?;
            if brush.contents & crate::water::LIQUID_CONTENTS != 0 && !brush.liquid_pool() {
                let (low, high) =
                    crate::water_analog::brush_bounds(map, brush, &mut poses, control)?;
                if !self.scope.covers(low, high) {
                    return Err(format!(
                        "Include the entire detail or brush-model liquid on solid:{} in the region",
                        brush.id
                    ));
                }
            }
            let Some(slab) = expected.remove(&brush.id) else {
                continue;
            };
            let faces = brush.sides.iter().filter(|side| !side.bevel);
            let exact = faces.clone().count() == 6
                && slab.planes().into_iter().all(|expected| {
                    faces.clone().any(|side| {
                        let plane = map.planes.get(side.plane);
                        plane.normal == expected.normal
                            && plane.dist == expected.dist
                            && side.winding.is_some()
                    })
                });
            if brush.entity != 0
                || brush.contents != contents::SOLID
                || brush.mins != slab.mins
                || brush.maxs != slab.maxs
                || !exact
            {
                return Err(format!(
                    "Compile region seal at {} to {} changed during brush conversion. Align the region boundaries to the grid or move them away from nearby faces",
                    slab.mins, slab.maxs
                ));
            }
        }
        if !expected.is_empty() {
            return Err("Compile region lost a sealing brush during conversion".into());
        }
        Ok(())
    }

    pub(super) fn validate_flood(
        &self,
        tree: &crate::tree::Tree,
        planes: &crate::planes::PlaneSet,
        control: &Control,
    ) -> Result<(), String> {
        let boxes = self.scope.boxes();
        let mut missing = boxes
            .iter()
            .copied()
            .filter(|bounds| {
                let center = (bounds.mins + bounds.maxs) * 0.5;
                tree.nodes[tree.leaf_at(center, planes)].solid()
            })
            .collect::<Vec<_>>();
        for index in tree.preorder() {
            control.checkpoint()?;
            let node = &tree.nodes[index];
            if node.split.is_some() || node.solid() {
                continue;
            }
            let sides = &node.volume.sides;
            let center = sides
                .iter()
                .map(|side| side.winding.center())
                .sum::<DVec3>()
                / sides.len() as f64;
            if !self.scope.contains(center) {
                return Err(format!(
                    "Found open space at {center} outside the selected regions. Check entity origins and region boundaries"
                ));
            }
            if missing.is_empty() {
                continue;
            }
            let (mins, maxs) = node.volume.bounds();
            missing.retain(|bounds| {
                if !mins.cmplt(bounds.maxs).all() || !maxs.cmpgt(bounds.mins).all() {
                    return true;
                }
                // If the box center is solid, an open leaf must cross the box interior.
                !sides.iter().any(|side| {
                    let mut points = side.winding.0.clone();
                    for plane in bounds.planes() {
                        points = plane.clip_behind_exact(&points);
                        if points.is_empty() {
                            return false;
                        }
                    }
                    (0..3).all(|axis| {
                        points.iter().any(|p| p[axis] > bounds.mins[axis])
                            && points.iter().any(|p| p[axis] < bounds.maxs[axis])
                    })
                })
            });
        }
        if let Some(bounds) = missing.first() {
            return Err(format!(
                "No open space survived in the compile region from {} to {}. Include a point entity in open space in each separate area or remove the box",
                bounds.mins, bounds.maxs
            ));
        }
        Ok(())
    }
}

pub(super) fn is_global(classname: &str) -> bool {
    ["light_environment", "water_lod_control"]
        .iter()
        .any(|name| classname.eq_ignore_ascii_case(name))
}

pub(super) struct Prepared<'a> {
    pub vmf: Cow<'a, Vmf>,
    pub region: Option<RegionSummary>,
    pub terrain_side_aliases: Vec<TerrainSideAliases>,
    pub liquid_cuts: liquid::Cuts<'a>,
}

pub(super) struct TerrainSideAliases {
    pub original_side: u32,
    pub piece_sides: Vec<u32>,
    pub original_base: [DVec3; 4],
}

impl TerrainSideAliases {
    pub fn sides(&self) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(self.original_side).chain(self.piece_sides.iter().copied())
    }
}

struct Receiver {
    base: Vec<DVec3>,
    domain: Bounds,
}

impl Receiver {
    fn retains(&self, frame: &Frame, scope: &Scope, work: &mut usize) -> Result<bool, String> {
        let mut charge = |n| {
            *work = work.saturating_add(n);
            *work <= crate::overlays::MAX_SPLIT_PROJECTION_WORK
        };
        let kept = scope.visit_gaps(self.domain, |gap| {
            let mut polygon = self.base.clone();
            for plane in gap.interior_planes(self.domain) {
                if !charge(polygon.len()) {
                    return false;
                }
                polygon = plane.clip_behind_exact(&polygon);
                if polygon.len() < 3 {
                    return true;
                }
            }
            charge(polygon.len()) && !frame.covers(&polygon)
        });
        if !charge(self.base.len()) {
            return Err("Compile region overlays exceed the projection work limit".into());
        }
        Ok(kept && frame.covers(&self.base))
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub solids: BTreeSet<u32>,
    pub entities: BTreeSet<u32>,
}

impl Selection {
    fn includes(&self, entity: &Entity, solid: u32) -> bool {
        self.entities.contains(&entity.id) && (!is_detail(entity) || self.solids.contains(&solid))
    }

    pub(super) fn retain(&self, vmf: &mut Vmf) {
        vmf.world
            .solids
            .retain(|solid| self.solids.contains(&solid.id));
        vmf.entities.retain_mut(|entity| {
            if !self.entities.contains(&entity.id) {
                return false;
            }
            if is_detail(entity) {
                entity
                    .solids
                    .retain(|solid| self.solids.contains(&solid.id));
            }
            true
        });
    }
}

fn is_overlay(classname: &str) -> bool {
    classname.eq_ignore_ascii_case("info_overlay")
        || classname.eq_ignore_ascii_case("info_overlay_transition")
}

fn check_side_bindings(
    vmf: &Vmf,
    selected: &Selection,
    batches: &[Vec<terrain::BatchCut<'_, '_>>],
    liquids: &liquid::Cuts<'_>,
    scope: &Scope,
    control: &Control,
) -> Result<(), String> {
    let cuts = terrain::affected_sides(batches);
    let originals = vmf.side_ids().collect::<BTreeSet<_>>();
    let mut overlay_references = 0;
    let mut projection_work = 0;
    for entity in vmf
        .entities
        .iter()
        .filter(|entity| selected.entities.contains(&entity.id))
    {
        control.checkpoint()?;
        let classname = entity.classname().unwrap_or("");
        let cubemap = classname.eq_ignore_ascii_case("env_cubemap");
        let mut check = |id: u32, projection: Option<&Frame>| {
            let receiver = || format!("{classname} (entity:{}, side:{id})", entity.id);
            if !originals.contains(&id) {
                return Err(format!(
                    "Compile region cannot bind {} to a missing source side",
                    receiver()
                ));
            }
            let target = match cuts.get(&id) {
                Some(None) => {
                    return Err(format!(
                        "Compile region cannot bind {} to a terrain brush side without displacement",
                        receiver()
                    ));
                }
                Some(Some(target)) => Some(target),
                None => liquids.receivers.get(&id),
            };
            if let (Some(frame), Some(target)) = (projection, target)
                && !target.retains(frame, scope, &mut projection_work)?
            {
                return Err(format!(
                    "Compile region cannot keep the complete projection for {}. Include all projected terrain or liquid",
                    receiver()
                ));
            }
            if liquids.removes_receiver(id, cubemap) {
                return Err(format!(
                    "Compile region liquid cut cannot preserve the binding for {}. Include the complete liquid or disable the region",
                    receiver()
                ));
            }
            Ok(())
        };
        if cubemap {
            if entity.properties.get_all("sides").count() > 1 {
                return Err(format!(
                    "Compile region requires unambiguous cubemap sides (entity:{})",
                    entity.id
                ));
            }
            for id in crate::cubemap_assets::binding::manual_side_ids(entity) {
                check(id?, None)?;
            }
        } else if is_overlay(classname) {
            let definitions = if overlay::water::is_transition(entity) {
                for id in ["sides", "sides2"]
                    .into_iter()
                    .flat_map(|key| entity.properties.get_all(key))
                    .flat_map(str::split_whitespace)
                {
                    check(
                        id.parse().map_err(|_| {
                            format!(
                                "Invalid {classname} receiver side {id} (entity:{})",
                                entity.id
                            )
                        })?,
                        None,
                    )?;
                }
                overlay::water::parse(entity)
            } else {
                overlay::parse(entity).map(|definition| vec![definition])
            }
            .map_err(|error| format!("entity:{}: {error}", entity.id))?;
            for definition in definitions {
                control.checkpoint()?;
                overlay_references += definition.sides.len();
                if overlay_references > crate::overlays::MAX_SOURCE_REFERENCES {
                    return Err(format!(
                        "Compile region overlay references exceed the build limit (entity:{})",
                        entity.id
                    ));
                }
                let frame = Frame::new(&definition)
                    .map_err(|error| format!("entity:{}: {error}", entity.id))?;
                for id in definition.sides {
                    check(id, Some(&frame))?;
                }
            }
        }
    }
    Ok(())
}

pub(super) struct RegionBrush {
    pub geometry: BrushGeometry,
    pub terrain_cut: Option<[DVec3; 2]>,
}

pub(super) fn intersecting_brush(
    solid: &Solid,
    scope: &Scope,
    report: &mut Report,
    control: &Control,
) -> Result<Option<RegionBrush>, String> {
    control.checkpoint()?;
    if solid.hidden {
        return Ok(None);
    }
    if solid.sides.len() > MAX_SIDES_PER_BRUSH {
        return Err(format!(
            "Compile region supports at most {MAX_SIDES_PER_BRUSH} sides per source brush"
        ));
    }
    let geometry = origins::checked_geometry(solid, report)
        .ok_or("Compile region cannot determine bounds of an invalid source brush")?;
    let (mut mins, mut maxs) = (geometry.mins, geometry.maxs);
    let mut terrain = false;
    for face in &geometry.faces {
        let Some(info) = &solid.sides[face.side].displacement else {
            continue;
        };
        control.checkpoint()?;
        terrain = true;
        let (_, mesh) = crate::map::terrain::checked_mesh(face, info)?;
        for point in mesh.positions {
            mins = mins.min(point);
            maxs = maxs.max(point);
        }
    }
    if !scope.intersects(mins, maxs) {
        return Ok(None);
    }
    Ok(Some(RegionBrush {
        geometry,
        terrain_cut: (terrain && !scope.covers(mins, maxs)).then_some([mins, maxs]),
    }))
}

fn selected_geometry<'a>(
    solid: &'a Solid,
    scope: &Scope,
    materials: &mut Materials<'_>,
    cuts: &mut Vec<terrain::Cut<'a>>,
    report: &mut Report,
    control: &Control,
) -> Result<Option<BrushGeometry>, String> {
    let Some(brush) = intersecting_brush(solid, scope, report, control)? else {
        return Ok(None);
    };
    if let Some(bounds) = brush.terrain_cut {
        if cuts.len() == MAX_TERRAIN_SOURCES {
            return Err(format!(
                "Compile regions support up to {MAX_TERRAIN_SOURCES} terrain cuts (solid:{})",
                solid.id
            ));
        }
        cuts.push(terrain::Cut::prepare(
            solid,
            &brush.geometry,
            bounds,
            scope,
            materials,
            control,
        )?);
    }
    Ok(Some(brush.geometry))
}

fn selected_helper(
    entity: &Entity,
    scope: &Scope,
    report: &mut Report,
    control: &Control,
) -> Result<bool, String> {
    let classname = entity.classname().unwrap_or("brush helper");
    let mut intersects = false;
    let mut outside = None;
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        if solid.sides.len() > MAX_SIDES_PER_BRUSH {
            return Err(format!(
                "Compile region supports at most {MAX_SIDES_PER_BRUSH} sides per source brush (entity:{}, solid:{})",
                entity.id, solid.id
            ));
        }
        let geometry = origins::checked_geometry(solid, report).ok_or_else(|| {
            format!(
                "Compile region cannot determine the complete bounds of an invalid {classname} (entity:{}, solid:{})",
                entity.id, solid.id
            )
        })?;
        intersects |= scope.intersects(geometry.mins, geometry.maxs);
        if !scope.covers(geometry.mins, geometry.maxs) {
            outside = Some(geometry.center());
        }
    }
    if !intersects {
        return Ok(entity.solids.is_empty());
    }
    if let Some(position) = outside {
        let message = format!(
            "{classname} crosses a compile-region boundary; include every visible brush in the helper or disable the region (entity:{})",
            entity.id
        );
        report.diagnostics.push(Diagnostic::error(
            message.clone(),
            Some(format!("entity:{}", entity.id)),
            Some(position),
        ));
        return Err(message);
    }
    Ok(true)
}

fn origin(entity: &Entity) -> Result<Option<DVec3>, String> {
    let point = entity.origin();
    if entity.properties.get("origin").is_some()
        && !point.is_some_and(|point| {
            point.is_finite() && point.abs().max_element() <= crate::map::MAX_COMPILE_COORD
        })
    {
        return Err(format!(
            "Compile region requires a valid finite origin within Source bounds (entity:{})",
            entity.id
        ));
    }
    Ok(point)
}

pub(super) enum EntitySelection {
    Whole(bool),
    ByBrush,
    ByPivot,
}

pub(super) fn select_entity(
    entity: &Entity,
    scope: &Scope,
    report: &mut Report,
    control: &Control,
) -> Result<EntitySelection, String> {
    use EntitySelection::*;

    let classname = entity.classname().unwrap_or("");
    if is_overlay(classname) || classname.eq_ignore_ascii_case("info_lighting") {
        return Ok(Whole(true));
    }
    let point = origin(entity)?;
    if [
        "prop_detail",
        "detail_prop",
        "prop_detail_sprite",
        "func_instance",
    ]
    .iter()
    .any(|name| classname.eq_ignore_ascii_case(name))
    {
        return Ok(Whole(scope.contains(point.unwrap_or(DVec3::ZERO))));
    }
    if [
        "func_occluder",
        "func_areaportal",
        "func_areaportalwindow",
        "func_viscluster",
    ]
    .iter()
    .any(|name| classname.eq_ignore_ascii_case(name))
    {
        return selected_helper(entity, scope, report, control).map(Whole);
    }
    if is_detail(entity) {
        return Ok(ByBrush);
    }
    if entity.solids.iter().any(|solid| !solid.hidden) {
        return Ok(ByPivot);
    }
    Ok(Whole(
        is_global(classname) || point.is_none_or(|point| scope.contains(point)),
    ))
}

pub(super) fn prepare_with_material_sources<'a>(
    source: &'a Vmf,
    fs: &GameFs,
    report: &mut Report,
    control: &Control,
    material_sources: Option<&crate::asset_sources::BuildMaterialSources>,
) -> Result<Prepared<'a>, String> {
    let Some(scope) = compile_region::active(source).map_err(|error| error.to_string())? else {
        return Ok(Prepared {
            vmf: Cow::Borrowed(source),
            region: None,
            terrain_side_aliases: Vec::new(),
            liquid_cuts: liquid::Cuts::default(),
        });
    };
    if source.object_ids().take(MAX_OBJECTS + 1).count() > MAX_OBJECTS
        || source.side_ids().take(MAX_SIDES + 1).count() > MAX_SIDES
    {
        return Err(format!(
            "Compile region preprocessing is limited to {MAX_OBJECTS} source objects and {MAX_SIDES} source sides"
        ));
    }
    source.validate_ids().map_err(|error| error.to_string())?;
    let mut materials = match material_sources {
        Some(sources) => {
            Materials::with_build_sources(fs, crate::materials::Requirements::Compile, sources)
        }
        None => Materials::new(fs),
    };
    let shell_index = materials.load(SHELL_MATERIAL)?;
    let shell = materials.get(shell_index);
    if !shell.found
        || !shell.draws
        || shell.contents != contents::SOLID
        || shell.surface & (surf::SKY | surf::SKY2D | surf::WARP) != 0
    {
        return Err("Compile region sealing requires a mounted tools/toolsblack material with solid, rendering semantics".into());
    }
    let mut selected = Selection::default();
    let mut terrain_cuts = Vec::new();
    let mut liquid_cuts = liquid::Cuts::default();
    for solid in &source.world.solids {
        if let Some(geometry) = selected_geometry(
            solid,
            &scope,
            &mut materials,
            &mut terrain_cuts,
            report,
            control,
        )? {
            liquid_cuts.prepare_world(solid, &scope, &geometry, &mut materials, control)?;
            selected.solids.insert(solid.id);
        }
    }
    for entity in source.entities.iter().filter(|entity| !entity.hidden) {
        control.checkpoint()?;
        if let Some(diagnostic) = crate::map::unresolved_instance_diagnostic(entity) {
            return Err(format!("{} (entity:{})", diagnostic.message, entity.id));
        }
        let selection = select_entity(entity, &scope, report, control)?;
        if let EntitySelection::Whole(include) = selection {
            if include {
                selected.entities.insert(entity.id);
            }
        } else if matches!(selection, EntitySelection::ByBrush) {
            for solid in &entity.solids {
                if selected_geometry(
                    solid,
                    &scope,
                    &mut materials,
                    &mut terrain_cuts,
                    report,
                    control,
                )?
                .is_some()
                {
                    selected.solids.insert(solid.id);
                    selected.entities.insert(entity.id);
                }
            }
        } else {
            let plan = origins::prepare_origins(&mut materials, entity, report, control)?;
            if report.has_errors() {
                return Err("Compile region cannot resolve a brush-entity pivot".into());
            }
            let pivot = plan.position.unwrap_or(DVec3::ZERO);
            let include = scope.contains(pivot);
            let analog = crate::water_analog::declared(entity);
            if let Some(kind) = analog {
                for solid in entity
                    .solids
                    .iter()
                    .filter(|solid| !solid.hidden && !plan.volumes.contains(&solid.id))
                {
                    control.checkpoint()?;
                    liquid_cuts.prepare_analog(entity, kind, solid, pivot, &scope, report)?;
                }
            }
            if include {
                selected.entities.insert(entity.id);
            }
        }
    }
    let terrain_batches =
        terrain::batches(source, &terrain_cuts, &selected.solids, &scope, control)?;
    if !terrain_batches.is_empty() || !liquid_cuts.is_empty() {
        check_side_bindings(
            source,
            &selected,
            &terrain_batches,
            &liquid_cuts,
            &scope,
            control,
        )?;
    }
    let mut summary = RegionSummary {
        scope,
        shell_thickness: compile_region::SHELL_THICKNESS,
        boundary_material: SHELL_MATERIAL.into(),
        included: Vec::new(),
        omitted: Vec::new(),
        generated_brushes: Vec::new(),
    };
    for solid in &source.world.solids {
        let list = if selected.solids.contains(&solid.id) {
            &mut summary.included
        } else {
            &mut summary.omitted
        };
        list.push(format!("solid:{}", solid.id));
    }
    for entity in &source.entities {
        let list = if selected.entities.contains(&entity.id) {
            &mut summary.included
        } else {
            &mut summary.omitted
        };
        list.push(format!("entity:{}", entity.id));
    }
    let mut document = Document::try_new(source.clone()).map_err(|error| error.to_string())?;
    if !terrain_cuts.is_empty() {
        document
            .edit("omit hidden overlays", |tx| {
                for entity in source
                    .entities
                    .iter()
                    .filter(|entity| entity.hidden && entity.classname().is_some_and(is_overlay))
                {
                    control.checkpoint().map_err(EditError::Invalid)?;
                    tx.remove(ObjectId::Entity(entity.id))?;
                }
                Ok(())
            })
            .map_err(|error| error.to_string())?;
    }
    liquid_cuts.apply(&mut document, &mut materials, control)?;
    selected.solids.extend(liquid_cuts.generated_solids());
    let mut terrain_side_aliases = Vec::with_capacity(terrain_cuts.len());
    let mut generated_patches = 0;
    for batch in terrain_batches {
        let pieces = terrain::apply(
            &batch,
            &mut document,
            &selected,
            &mut materials,
            control,
            &summary.scope,
        )?;
        for (planned, result) in batch.iter().zip(&pieces) {
            report.diagnostics.push(Diagnostic::info(
                planned.diagnostic(result),
                Some(format!("solid:{}", planned.cut.solid.id)),
                None,
            ));
        }
        for pieces in pieces {
            generated_patches += pieces.solids.len();
            if generated_patches > MAX_GENERATED_TERRAIN_PATCHES {
                return Err(format!(
                    "Compile region terrain exceeds {MAX_GENERATED_TERRAIN_PATCHES} generated patches across all cuts"
                ));
            }
            selected.solids.extend(pieces.solids);
            terrain_side_aliases.push(pieces.aliases);
        }
    }
    let shell = document
        .edit("compile region boundary", |tx| {
            liquid_cuts.trim_analogs(tx)?;
            summary
                .scope
                .shell()
                .iter()
                .map(|slab| {
                    control.checkpoint().map_err(EditError::Invalid)?;
                    let mut solid = edit::block_solid(tx, slab.mins, slab.maxs, SHELL_MATERIAL)?;
                    for side in &mut solid.sides {
                        side.lightmap_scale = BOUNDARY_LIGHTMAP_SCALE;
                    }
                    Ok(solid)
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| error.to_string())?;
    let mut vmf = document.into_vmf();
    selected.retain(&mut vmf);
    summary.generated_brushes = shell.iter().map(|solid| solid.id).collect();
    vmf.world.solids.extend(shell);
    let brushes = if terrain_side_aliases.is_empty() && liquid_cuts.is_empty() {
        "Intersecting world/detail brushes and included brush models stay whole."
    } else {
        "Intersecting ordinary brushes stay whole. Terrain and water can be trimmed."
    };
    report.diagnostics.push(Diagnostic::warning(format!("Sealed compile region uses a black solid boundary, includes {} source objects and omits {}. {brushes} References are unchanged and outside targets may be absent. Disable the region to check full-map leaks.", summary.included.len(), summary.omitted.len()), None, None));
    Ok(Prepared {
        vmf: Cow::Owned(vmf),
        region: Some(summary),
        terrain_side_aliases,
        liquid_cuts,
    })
}
