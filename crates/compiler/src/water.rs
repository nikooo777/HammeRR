use std::collections::{BTreeSet, HashMap};

use glam::DVec3;
use source_formats::bsp::{self, contents, surf};
use source_formats::vmt;

use crate::faces::Face;
use crate::map::{Map, MapBrush, MapSide};
use crate::physics::liquid::Flow;
use crate::portals::Portal;
use crate::tree::Tree;
use crate::{Control, Diagnostic, Report};

pub(crate) const LIQUID_CONTENTS: i32 = contents::WATER | contents::SLIME;
const SURFACE_EPSILON: f64 = 0.01;
const NORMAL_EPSILON: f64 = 1e-8;

pub(crate) fn has_horizontal_surface(map: &Map, brush: &MapBrush) -> bool {
    brush.contents & LIQUID_CONTENTS == contents::WATER && horizontal_surface(map, brush).is_some()
}

pub(crate) fn horizontal_surface<'a>(map: &Map, brush: &'a MapBrush) -> Option<&'a MapSide> {
    if !brush.liquid_pool() || brush.contents & LIQUID_CONTENTS == LIQUID_CONTENTS {
        return None;
    }
    brush.material_sides().find(|side| {
        side.visible
            && side.winding.is_some()
            && map.materials.get(side.material).contents & LIQUID_CONTENTS
                == brush.contents & LIQUID_CONTENTS
            && map
                .planes
                .get(side.plane)
                .normal
                .abs_diff_eq(DVec3::Z, NORMAL_EPSILON)
    })
}

pub(crate) struct InwardSurface {
    pub texinfo: usize,
    pub paired: bool,
}

pub(crate) fn inward_material(
    map: &Map,
    brush: &MapBrush,
    side: &MapSide,
) -> Option<InwardSurface> {
    if brush.entity != 0
        && side.visible
        && !side.bevel
        && map.water_analogs.contains_key(&brush.entity)
    {
        return map
            .water_bottom_texinfos
            .get(&side.texinfo)
            .map(|&texinfo| InwardSurface {
                texinfo,
                paired: false,
            });
    }
    if !brush.liquid_pool() || !side.visible || side.bevel {
        return None;
    }
    if brush.contents & LIQUID_CONTENTS == contents::SLIME {
        return (horizontal_surface(map, brush).is_some()
            && map.materials.get(side.material).contents & LIQUID_CONTENTS == contents::SLIME)
            .then_some(InwardSurface {
                texinfo: side.texinfo,
                paired: true,
            });
    }
    let normal = map.planes.get(side.plane).normal;
    if !has_horizontal_surface(map, brush) {
        return None;
    }
    Some(InwardSurface {
        texinfo: *map.water_bottom_texinfos.get(&side.texinfo)?,
        paired: !normal.abs_diff_eq(DVec3::Z, NORMAL_EPSILON),
    })
}

fn validate_slime_pair(
    name: &str,
    structural: bool,
    materials: &mut crate::materials::Materials<'_>,
    sources: &crate::asset_sources::BuildMaterialSources,
    control: &Control,
) -> Result<(), String> {
    use crate::water_dependencies::GenericLiquid::Slime;

    let surface = crate::brush_shadow_casters::validate_material(name, sources, control, false)?;
    if !structural {
        return Slime.standalone(name, |key| surface.get(key));
    }
    let Some(bottom) = Slime.top(name, |key| surface.get(key))? else {
        return Ok(());
    };
    let index = materials.load(&bottom)?;
    let info = materials.get(index);
    if !info.found {
        return Err(format!("Slime $bottommaterial {bottom} was not found"));
    }
    if let crate::materials::MetricState::Unavailable(reason) = &info.metrics {
        return Err(format!("Slime $bottommaterial {bottom}: {reason}"));
    }
    if !info.draws || info.contents != contents::WATER || !info.unsupported_flags.is_empty() {
        return Err(format!(
            "Slime $bottommaterial {bottom} requires visible WATER contents without unsupported compile flags"
        ));
    }
    crate::brush_shadow_casters::validate_material(&bottom, sources, control, false)
        .and_then(|resolved| Slime.bottom(|key| resolved.get(key)))
        .map_err(|error| format!("Slime $bottommaterial {bottom}: {error}"))
}

pub(crate) fn validate_static_slime_materials(
    map: &mut Map,
    sources: &crate::asset_sources::BuildMaterialSources,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    let mut checked = BTreeSet::new();
    for brush in &map.brushes {
        control.checkpoint()?;
        if brush.contents & contents::SLIME == 0 {
            continue;
        }
        if !map.materials.uses_build_sources(sources) {
            return Err("Static slime requires the original compiler material source owner".into());
        }
        let structural = brush.liquid_pool();
        for side in brush.material_sides() {
            let material = map.materials.get(side.material);
            if material.contents & contents::SLIME == 0
                || !checked.insert((side.material, structural))
            {
                continue;
            }
            let name = material.name.to_ascii_lowercase();
            if let Err(error) =
                validate_slime_pair(&name, structural, &mut map.materials, sources, control)
            {
                report.diagnostics.push(Diagnostic::error(
                    format!("Static slime requires opaque static LightmappedGeneric, UnlitGeneric or scalar Patch materials; {name}: {error}"),
                    Some(format!("solid:{}", brush.id)),
                    Some((brush.mins + brush.maxs) * 0.5),
                ));
            }
        }
    }
    Ok(())
}

fn check_standalone(map: &Map, brush: &MapBrush) -> Result<(), String> {
    if !matches!(
        brush.contents & !contents::DETAIL,
        contents::WATER | contents::SLIME
    ) {
        return Err("Keep WATER, SLIME and other collision contents on separate brushes".into());
    }
    for side in brush.material_sides() {
        let info = map.materials.get(side.material);
        check_standalone_material(info, side.visible, brush.entity == 0)?;
    }
    Ok(())
}

pub(crate) fn check_standalone_material(
    info: &crate::materials::MaterialInfo,
    visible: bool,
    detail: bool,
) -> Result<(), String> {
    if !info.found || !info.unsupported_flags.is_empty() {
        return Err(format!(
            "Liquid brush material {} is missing or has unsupported compile flags",
            info.name
        ));
    }
    if info.contents & contents::WATER == 0 {
        return Ok(());
    }
    if !visible {
        if info.water
            || info.surface != (surf::NODRAW | surf::NOLIGHT | surf::WARP)
            || info.bottom_material.is_some()
        {
            return Err(format!(
                "{} needs a plain nodraw %compilewater material without a bottom",
                info.name
            ));
        }
    } else if detail {
        return Err(format!(
            "{} needs the world water draw pass. Use a structural pool or put %compilewater on an invisible detail face",
            info.name
        ));
    } else {
        info.check_inline_water()?;
    }

    Ok(())
}

fn admit_detail(map: &Map, brush: &MapBrush, report: &mut Report) {
    let object = Some(format!("solid:{}", brush.id));
    let position = Some((brush.mins + brush.maxs) * 0.5);
    report.diagnostics.push(match check_standalone(map, brush) {
        Ok(()) => Diagnostic::info(
            "Detail liquid supplies point contents and outward faces only. Use a structural pool for water depth, fog or buoyancy",
            object,
            position,
        ),
        Err(message) => Diagnostic::error(message, object, position),
    });
}

pub(crate) fn admit_model(map: &Map, index: usize, report: &mut Report) {
    let owner = &map.entities[index];
    let Some(liquid) = owner
        .brushes
        .iter()
        .map(|&id| map.brushes[id].contents & LIQUID_CONTENTS)
        .find(|&contents| contents != 0)
    else {
        return;
    };
    for &id in &owner.brushes {
        let brush = &map.brushes[id];
        let result = if brush.contents & LIQUID_CONTENTS != liquid {
            Err(format!(
                "{} combines different liquid or dry brushes in one model. Split the entity by contents",
                owner.classname
            ))
        } else {
            check_standalone(map, brush)
        };
        if let Err(message) = result {
            report.diagnostics.push(Diagnostic::error(
                message,
                Some(format!("solid:{}", brush.id)),
                Some((brush.mins + brush.maxs) * 0.5 + owner.origin.unwrap_or(DVec3::ZERO)),
            ));
            return;
        }
    }
    report.diagnostics.push(Diagnostic::warning(
        format!("{} draws outward liquid faces. The entity class controls collision. Use func_water_analog for moving water or a structural pool for swimming, buoyancy and fog", owner.classname),
        Some(format!("entity:{}", owner.id)),
        owner.origin,
    ));
}

pub(crate) fn prepare_materials(
    map: &mut Map,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    let mut surfaces = HashMap::new();
    for brush in &map.brushes {
        control.checkpoint()?;
        if brush.liquid_detail() {
            admit_detail(map, brush, report);
            continue;
        }
        if !has_horizontal_surface(map, brush) {
            continue;
        }
        for side in brush.material_sides() {
            if !side.visible || map.materials.get(side.material).contents & contents::WATER == 0 {
                continue;
            }
            surfaces
                .entry(side.texinfo)
                .or_insert((side.material, brush.id, false));
        }
    }
    for &carrier in map.water_analogs.values() {
        if let Some(side) = carrier.rendered_top(map) {
            surfaces.insert(
                side.texinfo,
                (side.material, map.brushes[carrier.brush].id, true),
            );
        }
    }
    let mut surfaces: Vec<_> = surfaces.into_iter().collect();
    surfaces.sort_unstable_by_key(|&(texinfo, _)| texinfo);
    for (texinfo, (material, brush, moving)) in surfaces {
        control.checkpoint()?;
        let info = map.materials.get(material);
        let Some(name) = info.bottom_material.clone() else {
            report.diagnostics.push(Diagnostic::warning(
                format!(
                    "Water material {} has no $bottommaterial; its surface has no below-water face",
                    info.name
                ),
                Some(format!("solid:{brush}")),
                None,
            ));
            continue;
        };
        let path = vmt::material_path(&name);
        let material_name = path
            .strip_prefix("materials/")
            .and_then(|name| name.strip_suffix(".vmt"))
            .ok_or("Water bottom material has an invalid material path")?;
        let bottom = match map.materials.load(material_name) {
            Ok(material) => material,
            Err(error) => {
                report.diagnostics.push(Diagnostic::error(
                    format!("Water $bottommaterial {name} could not be loaded: {error}"),
                    Some(format!("solid:{brush}")),
                    None,
                ));
                continue;
            }
        };
        if !map.materials.get(bottom).found {
            report.diagnostics.push(Diagnostic::error(
                format!("Water $bottommaterial {name} was not found"),
                Some(format!("solid:{brush}")),
                None,
            ));
            continue;
        }
        if moving && let Err(error) = map.materials.get(bottom).check_generic_water(false) {
            report.diagnostics.push(Diagnostic::error(
                format!("Water $bottommaterial: {error}"),
                Some(format!("solid:{brush}")),
                None,
            ));
            continue;
        }
        let mut info = map.texinfos.infos[texinfo];
        info.texdata = i32::try_from(map.texture_data(bottom))
            .map_err(|_| "Water bottom material exceeds the BSP texdata index limit")?;
        let bottom_texinfo = map.texinfos.add(info);
        map.water_bottom_texinfos.insert(texinfo, bottom_texinfo);
    }
    Ok(())
}

pub(crate) struct Water {
    pub leaves: Vec<i16>,
    pub fog_tests: Vec<bool>,
    pub records: Vec<bsp::LeafWaterData>,
    pub fluids: Vec<FluidRegion>,
    surfaces: Vec<(DVec3, DVec3)>,
}

pub(crate) struct FluidRegion {
    pub record: usize,
    pub flow: Flow,
    pub leaves: Vec<usize>,
}

#[derive(Clone, Copy)]
struct Candidate {
    brush: usize,
    surface: f64,
    texinfo: usize,
    material: usize,
    depth_material: usize,
    contents: i32,
    bottom: f64,
}

impl Candidate {
    fn joins(self, other: Self, map: &Map) -> Result<bool, String> {
        if self.surface != other.surface
            || self.material != other.material
            || self.contents != other.contents
        {
            return Ok(false);
        }
        let first = &map.brushes[self.brush];
        let second = &map.brushes[other.brush];
        if self.brush != other.brush && map.liquid.flow(first.id) != map.liquid.flow(second.id) {
            return Err(format!(
                "Connected liquid brushes {} and {} have different currents or damping. Match the effective pool settings or separate the brushes",
                liquid_source(map, first),
                liquid_source(map, second)
            ));
        }
        // A reflection alias can split depth records, but it cannot isolate currents.
        Ok(self.depth_material == other.depth_material)
    }
}

fn liquid_source(map: &Map, brush: &MapBrush) -> String {
    match horizontal_surface(map, brush)
        .and_then(|top| top.source_id)
        .and_then(|id| map.split_liquid_sides.get(&id))
    {
        Some((side, _)) => format!("side:{side}"),
        None => format!("solid:{}", brush.id),
    }
}

pub(crate) fn build(
    map: &Map,
    tree: &Tree,
    portals: &[Portal],
    report: &mut Report,
    control: &Control,
) -> Result<Water, String> {
    let mut water = Water {
        leaves: vec![-1; tree.nodes.len()],
        fog_tests: vec![false; tree.nodes.len()],
        records: Vec::new(),
        fluids: Vec::new(),
        surfaces: Vec::new(),
    };
    let mut brushes = vec![None; map.brushes.len()];
    let mut required_wet = BTreeSet::new();
    let submerged_materials = map
        .brushes
        .iter()
        .filter_map(|brush| brush.submerged_top.as_ref().map(|top| top.material))
        .collect::<BTreeSet<_>>();
    for (index, brush) in map.brushes.iter().enumerate() {
        control.checkpoint()?;
        if !brush.liquid_pool() {
            continue;
        }
        if brush.contents & LIQUID_CONTENTS == LIQUID_CONTENTS {
            report.diagnostics.push(Diagnostic::error(
                "A liquid brush cannot combine WATER and SLIME contents; use separate non-overlapping volumes",
                Some(format!("solid:{}", brush.id)),
                Some((brush.mins + brush.maxs) * 0.5),
            ));
            continue;
        }
        if brush.contents & contents::SLIME != 0
            && brush.material_sides().any(|side| {
                let material = map.materials.get(side.material);
                material.contents & contents::SLIME != 0
                    && (material.water
                        || material.surface & (surf::WARP | surf::TRANS) != 0
                        || material.contents & contents::TRANSLUCENT != 0)
            })
        {
            report.diagnostics.push(Diagnostic::error(
                "Static slime requires opaque non-Water materials; Water shaders and translucent slime are unsupported",
                Some(format!("solid:{}", brush.id)),
                Some((brush.mins + brush.maxs) * 0.5),
            ));
            continue;
        }
        let top = horizontal_surface(map, brush);
        let Some(top) = top else {
            report.diagnostics.push(Diagnostic::error(
                "CS:S uses one height for liquid fog and view clipping. Keep a visible horizontal liquid top and slope the banks instead",
                Some(format!("solid:{}", brush.id)),
                Some((brush.mins + brush.maxs) * 0.5),
            ));
            continue;
        };
        if map.liquid.has_override(brush.id)
            || brush.submerged_top.is_some()
            || top
                .source_id
                .is_some_and(|id| map.split_liquid_sides.contains_key(&id))
        {
            required_wet.insert(index);
        }
        // A submerged top has no rendered face to carry its reflection alias.
        let depth_material = if submerged_materials.contains(&top.material) {
            map.texdata[map.texinfos.infos[top.texinfo].texdata as usize]
        } else {
            top.material
        };
        let plane = map.planes.get(top.plane);
        brushes[index] = Some(Candidate {
            brush: index,
            surface: plane.dist,
            texinfo: top.texinfo,
            material: top.material,
            depth_material,
            contents: brush.contents & LIQUID_CONTENTS,
            bottom: brush.mins.z,
        });
        for side in brush.material_sides() {
            if side.visible && map.materials.get(side.material).contents & LIQUID_CONTENTS != 0 {
                let winding = side
                    .winding
                    .as_ref()
                    .ok_or("Liquid face has no surface winding")?;
                water.surfaces.push(winding.bounds());
            }
        }
    }
    if report.has_errors() || water.surfaces.is_empty() {
        return Ok(water);
    }
    let mut candidates = vec![None; tree.nodes.len()];
    let order = tree.preorder();
    for &index in &order {
        control.checkpoint()?;
        let node = &tree.nodes[index];
        if node.split.is_some() || node.solid() || node.contents & LIQUID_CONTENTS == 0 {
            continue;
        }
        let mut chosen: Option<Candidate> = None;
        for &brush in &node.brushes {
            let Some(candidate) = brushes[brush] else {
                continue;
            };
            if let Some(prior) = chosen
                && !prior.joins(candidate, map)?
            {
                report.diagnostics.push(Diagnostic::error("Overlapping liquid brushes with different surfaces or materials are not supported yet; split them into non-overlapping volumes", Some(liquid_source(map, &map.brushes[brush])), Some(node.volume.bounds().0)));
                break;
            }
            required_wet.remove(&brush);
            chosen = Some(match chosen {
                Some(prior) => Candidate {
                    bottom: prior.bottom.min(candidate.bottom),
                    ..prior
                },
                None => candidate,
            });
        }
        if let Some(candidate) = chosen {
            candidates[index] = Some(Candidate {
                bottom: node.volume.bounds().0.z.max(candidate.bottom),
                ..candidate
            });
        }
    }
    if report.has_errors() {
        return Ok(water);
    }
    if let Some(&index) = required_wet.first() {
        let brush = &map.brushes[index];
        if map.liquid.has_override(brush.id) {
            return Err(format!(
                "Pool settings at {} have no open wet leaf. Expose part of the liquid and include a point entity in open space",
                liquid_source(map, brush)
            ));
        }
        return Err(format!(
            "Compile region liquid piece at {} has no open wet leaf ({}). Include more of the liquid and a point entity in open space",
            (brush.mins + brush.maxs) * 0.5,
            liquid_source(map, brush)
        ));
    }
    let mut edges = vec![Vec::new(); tree.nodes.len()];
    for portal in portals {
        control.checkpoint()?;
        let [a, b] = portal.leaves;
        if let (Some(&Some(left)), Some(&Some(right))) = (candidates.get(a), candidates.get(b))
            && portal
                .winding
                .0
                .iter()
                .all(|point| point.z <= left.surface + SURFACE_EPSILON)
            && left.joins(right, map)?
        {
            edges[a].push(b);
            edges[b].push(a);
        }
    }
    let mut visited = vec![false; tree.nodes.len()];
    let mut stored = HashMap::new();
    let mut fluid_ids = HashMap::new();
    for index in order {
        control.checkpoint()?;
        let Some(base) = candidates[index] else {
            continue;
        };
        if visited[index] {
            continue;
        }
        let mut pending = vec![index];
        let mut region = Vec::new();
        let mut bottom = base.bottom;
        visited[index] = true;
        while let Some(leaf) = pending.pop() {
            control.checkpoint()?;
            region.push(leaf);
            bottom = bottom.min(candidates[leaf].unwrap().bottom);
            for &next in &edges[leaf] {
                if !visited[next] {
                    visited[next] = true;
                    pending.push(next);
                }
            }
        }
        let texinfo = i16::try_from(base.texinfo)
            .map_err(|_| "Liquid surface texinfo exceeds the BSP short-index limit")?;
        let record = bsp::LeafWaterData {
            surface_z: base.surface as f32,
            min_z: bottom as f32,
            surface_texinfo: texinfo,
            padding: 0,
        };
        let key = (
            record.surface_z.to_bits(),
            record.min_z.to_bits(),
            record.surface_texinfo,
        );
        let id = if let Some(&id) = stored.get(&key) {
            id
        } else {
            if water.records.len() >= bsp::MAX_LEAF_WATER_RECORDS {
                return Err("BSP liquid region limit exceeded".into());
            }
            let id = water.records.len() as i16;
            water.records.push(record);
            stored.insert(key, id);
            id
        };
        // Separate pools can share a depth record but need different fluid controllers.
        let flow = map.liquid.flow(map.brushes[base.brush].id);
        let fluid = *fluid_ids.entry((id, flow.key())).or_insert_with(|| {
            water.fluids.push(FluidRegion {
                record: id as usize,
                flow,
                leaves: Vec::new(),
            });
            water.fluids.len() - 1
        });
        for leaf in region {
            water.leaves[leaf] = id;
            water.fluids[fluid].leaves.push(leaf);
        }
    }
    for fluid in &mut water.fluids {
        fluid.leaves.sort_unstable();
    }
    Ok(water)
}

impl Water {
    pub(crate) fn face_volume(&self, face: &Face, map: &Map, tree: &Tree) -> i16 {
        if map.texinfos.infos[face.texinfo].flags & surf::WARP == 0 {
            return -1;
        }
        if let Some(region) = face.water_region {
            return region;
        }
        let center = face.winding.center();
        let offset = map.planes.get(face.plane).normal * SURFACE_EPSILON;
        let behind = self.leaves[tree.leaf_at(center - offset, &map.planes)];
        if behind >= 0 {
            behind
        } else {
            face.leaves
                .iter()
                .map(|&leaf| self.leaves[leaf])
                .find(|&region| region >= 0)
                .unwrap_or(-1)
        }
    }

    pub(crate) fn distance(&self, bounds: (DVec3, DVec3)) -> u16 {
        self.surfaces
            .iter()
            .map(|&(mins, maxs)| {
                let gap = (mins - bounds.1).max(bounds.0 - maxs).max(DVec3::ZERO);
                gap.length().floor().clamp(0.0, f64::from(u16::MAX)) as u16
            })
            .min()
            .unwrap_or(u16::MAX)
    }
}
