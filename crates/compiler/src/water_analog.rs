mod travel;

use std::collections::{BTreeMap, BTreeSet};
pub(crate) use travel::{Travel, check_inputs};

use glam::DVec3;
use source_formats::bsp::{contents, surf};
use source_formats::vmf::Entity;

use crate::brush_model_pose::{Pose, component, initial_offset, initial_rotation};
use crate::emit::Model;
use crate::map::{MAX_COMPILE_COORD, Map, MapSide};
use crate::{Control, Diagnostic, PhysicsMode, Report};

#[derive(Clone, Copy)]
pub struct WaterBox {
    pub classname: &'static str,
    position_key: &'static str,
}

impl WaterBox {
    const ANALOG: Self = Self {
        classname: "func_water_analog",
        position_key: "StartPosition",
    };
    const DOOR: Self = Self {
        classname: "func_water",
        position_key: "spawnpos",
    };

    pub(crate) const KINDS: [Self; 2] = [Self::ANALOG, Self::DOOR];

    pub fn for_class(classname: &str) -> Option<Self> {
        Self::KINDS
            .into_iter()
            .find(|kind| classname.eq_ignore_ascii_case(kind.classname))
    }

    pub const fn defaults(self) -> [(&'static str, &'static str); 3] {
        [
            ("angles", "0 0 0"),
            (self.position_key, "0"),
            ("spawnflags", "0"),
        ]
    }
}

pub const WATER_ANALOG_CLASSNAME: &str = WaterBox::ANALOG.classname;
pub const WATER_ANALOG_DEFAULTS: [(&str, &str); 3] = WaterBox::ANALOG.defaults();

const GEOMETRY_EPSILON: f64 = 1e-6;
const MAX_FIELD_BYTES: usize = 128;
pub(crate) const MAX_CARRIERS: usize = source_formats::bsp::MAX_PHYSICS_MODELS - 1;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Carrier {
    pub entity: usize,
    pub brush: usize,
    pub travel: Travel,
    bounds: (DVec3, DVec3),
}

pub(crate) fn declared(entity: &Entity) -> Option<WaterBox> {
    entity
        .properties
        .get_all("classname")
        .find_map(WaterBox::for_class)
}

fn diagnostic(
    classname: &str,
    id: u32,
    origin: Option<DVec3>,
    message: impl std::fmt::Display,
) -> Diagnostic {
    Diagnostic::error(
        format!("Cannot compile {classname}: {message}"),
        Some(format!("entity:{id}")),
        origin.filter(|point| point.is_finite()),
    )
}

pub(crate) fn error(map: &Map, carrier: Carrier, message: impl std::fmt::Display) -> Diagnostic {
    let entity = &map.entities[carrier.entity];
    diagnostic(&entity.classname, entity.id, entity.origin, message)
}

fn zero(value: &str, count: usize) -> bool {
    if value.len() > MAX_FIELD_BYTES || !value.is_ascii() {
        return false;
    }
    let mut values = value.split_ascii_whitespace();
    for _ in 0..count {
        if !values
            .next()
            .is_some_and(|token| component(token).is_ok_and(|value| value == 0.0))
        {
            return false;
        }
    }
    values.next().is_none()
}

pub(crate) fn source_fields(entity: &Entity, kind: WaterBox) -> Result<Travel, String> {
    if entity.solids.len() != 1 || entity.solids[0].hidden {
        return Err("one visible cuboid brush with no hidden children is required".into());
    }
    if entity.solids[0].sides.len() != 6 {
        return Err("exactly six source sides are required for the water box".into());
    }
    if entity.solids[0]
        .sides
        .iter()
        .any(|side| side.displacement.is_some())
    {
        return Err("terrain is unsupported in a water volume".into());
    }
    if !entity.extra.is_empty() {
        return Err("water boxes do not support opaque runtime blocks".into());
    }
    let travel = Travel::read(entity, kind)?;
    for link in entity.connections.iter().flatten() {
        if matches!(travel, Travel::Fixed)
            || !["OnFullyOpen", "OnFullyClosed"]
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&link.output))
        {
            return Err("Moving water supports OnFullyOpen and OnFullyClosed outputs only".into());
        }
        map_core::connections::parse(link)?.validate(map_core::connections::separator(link))?;
    }
    let mut keys = BTreeSet::new();
    let mut pose = false;
    for (key, value) in entity.properties.iter() {
        let lower = key.to_ascii_lowercase();
        if !keys.insert(lower.clone()) {
            return Err(format!("duplicate {key} fields are unsupported"));
        }
        match lower.as_str() {
            "classname" if key == "classname" && value == kind.classname => {}
            "origin" => {
                initial_offset(&[(key.to_owned(), value.to_owned())])?;
                if value.len() > MAX_FIELD_BYTES || !value.is_ascii() {
                    return Err("origin requires at most 128 ASCII bytes".into());
                }
                let origin = entity
                    .origin()
                    .ok_or("an explicit finite origin is required")?;
                if !origin.is_finite()
                    || origin.abs().max_element() > MAX_COMPILE_COORD
                    || !origin.as_vec3().is_finite()
                {
                    return Err("origin must fit finite Source coordinates".into());
                }
            }
            "angles" | "angle" => {
                if pose || !zero(value, if lower == "angles" { 3 } else { 1 }) {
                    return Err("one absent or exact-zero angle/angles field is required".into());
                }
                pose = true;
            }
            "movedir" | "movedistance" | "speed" => {}
            field if field.eq_ignore_ascii_case(kind.position_key) => {}
            "spawnflags" => {
                if !zero(value, 1) {
                    return Err(format!("set {key} to 0 for water boxes"));
                }
            }
            "targetname" | "hammerid" => {}
            _ => return Err(format!("unsupported water box field {key}")),
        }
    }
    if !keys.contains("origin") {
        return Err("an explicit finite origin is required".into());
    }
    Ok(travel)
}

pub(crate) fn check_box(geometry: &map_core::BrushGeometry) -> Result<(), String> {
    geometry
        .check_axis_aligned_cuboid(GEOMETRY_EPSILON)
        .map_err(str::to_owned)
}

pub(crate) fn admit_source(entity: &Entity, kind: WaterBox, report: &mut Report) -> Option<Travel> {
    let result = source_fields(entity, kind).and_then(|travel| {
        let geometry = crate::map::origins::checked_geometry(&entity.solids[0], report)
            .ok_or("the cuboid geometry is invalid")?;
        check_box(&geometry)?;
        Ok(travel)
    });
    result
        .inspect_err(|message| {
            report.diagnostics.push(diagnostic(
                kind.classname,
                entity.id,
                entity.origin(),
                message,
            ));
        })
        .ok()
}

pub(crate) fn check_material(
    previous: &mut Option<usize>,
    index: usize,
    material: &crate::materials::MaterialInfo,
    normal: DVec3,
) -> Result<(), String> {
    if material.draws && material.found && normal.abs_diff_eq(DVec3::Z, GEOMETRY_EPSILON) {
        return material.check_generic_water(true);
    }
    if !material.found
        || material.contents != contents::SOLID
        || material.draws
        || material.hint
        || material.skip
        || material.surface != (surf::NODRAW | surf::NOLIGHT)
        || !material.unsupported_flags.is_empty()
    {
        return Err(format!(
            "material {} must be a found ordinary SOLID nodraw material without unsupported compile flags. Only the top may use visible water",
            material.name
        ));
    }
    if previous.replace(index).is_some_and(|other| other != index) {
        return Err("use the same ordinary SOLID nodraw material on all hidden sides".into());
    }
    Ok(())
}

pub(crate) fn admit_carrier(map: &mut Map, entity: usize, travel: Travel, report: &mut Report) {
    let owner = &map.entities[entity];
    let result: Result<Carrier, String> = (|| {
        if map.water_analogs.len() >= MAX_CARRIERS {
            return Err(format!(
                "at most {MAX_CARRIERS} retained water volumes are supported"
            ));
        }
        let &[brush] = owner.brushes.as_slice() else {
            return Err("one compiled ordinary SOLID cuboid is required".into());
        };
        let geometry = &map.brushes[brush];
        let native_mins = geometry.mins.as_vec3();
        let native_maxs = geometry.maxs.as_vec3();
        if !native_maxs.cmpgt(native_mins).all() {
            return Err("cuboid bounds collapse in native float coordinates".into());
        }
        let mut material_id = None;
        for side in geometry.material_sides() {
            let material = map.materials.get(side.material);
            check_material(
                &mut material_id,
                side.material,
                material,
                map.planes.get(side.plane).normal,
            )?;
        }
        let origin = owner
            .origin
            .ok_or("water box requires an explicit origin")?;
        let bounds = travel.bounds(origin, geometry.mins, geometry.maxs)?;
        Ok(Carrier {
            entity,
            brush,
            travel,
            bounds,
        })
    })();
    match result {
        Ok(carrier) => {
            // Cook one solid inline convex. Only its BSP brush and occupied leaf carry WATER.
            map.brushes[carrier.brush].contents = contents::SOLID;
            map.water_analogs.insert(entity, carrier);
        }
        Err(message) => report.diagnostics.push(diagnostic(
            &owner.classname,
            owner.id,
            owner.origin,
            message,
        )),
    }
}

impl Carrier {
    pub(crate) fn rendered_top<'a>(self, map: &'a Map<'_>) -> Option<&'a MapSide> {
        map.brushes[self.brush]
            .material_sides()
            .find(|side| side.visible)
    }
}

pub(crate) fn admit_mode(map: &Map, physics: PhysicsMode, report: &mut Report) {
    for &carrier in map.water_analogs.values() {
        if physics != PhysicsMode::Engine {
            report
                .diagnostics
                .push(error(map, carrier, "CS:S engine physics is required"));
        }
    }
}

fn touches(a: (DVec3, DVec3), b: (DVec3, DVec3)) -> bool {
    a.0.cmple(b.1 + DVec3::splat(GEOMETRY_EPSILON)).all()
        && b.0.cmple(a.1 + DVec3::splat(GEOMETRY_EPSILON)).all()
}

fn conservative_bounds(pose: Pose, mins: DVec3, maxs: DVec3) -> Result<(DVec3, DVec3), String> {
    let raw = pose.raw_and_stored_bounds(mins, maxs)?;
    let native_pose = Pose {
        offset: pose.offset.as_vec3().as_dvec3(),
        rotation: pose.rotation,
    };
    let native = native_pose.raw_and_stored_bounds(
        mins.min(mins.as_vec3().as_dvec3()),
        maxs.max(maxs.as_vec3().as_dvec3()),
    )?;
    Ok((raw.0.min(native.0), raw.1.max(native.1)))
}

pub(crate) fn stationary_bounds(
    origin: DVec3,
    mins: DVec3,
    maxs: DVec3,
) -> Result<(DVec3, DVec3), String> {
    conservative_bounds(
        Pose {
            offset: origin,
            rotation: None,
        },
        mins,
        maxs,
    )
}

fn boundary_contact(a: (DVec3, DVec3), b: (DVec3, DVec3)) -> bool {
    a.0.cmpeq(b.1).any() || a.1.cmpeq(b.0).any()
}

pub(crate) fn brush_bounds(
    map: &Map,
    brush: &crate::map::MapBrush,
    poses: &mut BTreeMap<usize, Pose>,
) -> Result<(DVec3, DVec3), String> {
    if let Some(water) = map.water_analogs.get(&brush.entity) {
        return Ok(water.bounds);
    }
    if brush.entity == 0 {
        return stationary_bounds(DVec3::ZERO, brush.mins, brush.maxs);
    }
    let pose = match poses.entry(brush.entity) {
        std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            let entity = &map.entities[brush.entity];
            let rotation = initial_rotation(&entity.classname, &entity.properties)?;
            let offset = if rotation.is_some() {
                initial_offset(&entity.properties)?
            } else {
                entity.origin.unwrap_or(DVec3::ZERO)
            };
            *entry.insert(Pose { offset, rotation })
        }
    };
    conservative_bounds(pose, brush.mins, brush.maxs)
}

pub(crate) fn admit_world(
    map: &Map,
    tree: &crate::tree::Tree,
    region: Option<&crate::RegionSummary>,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    if map.water_analogs.is_empty() {
        return Ok(());
    }
    let seal = region
        .into_iter()
        .flat_map(|r| &r.generated_brushes)
        .copied()
        .collect::<BTreeSet<_>>();
    let mut brushes = Vec::with_capacity(map.brushes.len());
    let mut poses = BTreeMap::<usize, Pose>::new();
    for other in &map.brushes {
        control.checkpoint()?;
        brushes.push(brush_bounds(map, other, &mut poses).map_err(|message| {
            format!(
                "Cannot establish bounds for solid:{} (entity:{}) beside a water box: {message}",
                other.id, map.entities[other.entity].id
            )
        })?);
    }
    let mut terrains = Vec::with_capacity(map.terrains.len());
    for terrain in &map.terrains {
        control.checkpoint()?;
        let mut bounds_other = (DVec3::MAX, DVec3::MIN);
        for &point in &terrain.mesh.positions {
            control.checkpoint()?;
            bounds_other = (bounds_other.0.min(point), bounds_other.1.max(point));
        }
        for point in terrain.native_positions()? {
            control.checkpoint()?;
            let point = DVec3::from_array(point.map(f64::from));
            bounds_other = (bounds_other.0.min(point), bounds_other.1.max(point));
        }
        terrains.push(bounds_other);
    }
    for &carrier in map.water_analogs.values() {
        control.checkpoint()?;
        let bounds = carrier.bounds;
        let mut contacts = BTreeSet::new();
        for (index, &other_bounds) in brushes.iter().enumerate() {
            if index == carrier.brush || !touches(bounds, other_bounds) {
                continue;
            }
            let other = &map.brushes[index];

            if matches!(carrier.travel, Travel::Fixed)
                && seal.contains(&other.id)
                && boundary_contact(bounds, other_bounds)
            {
                contacts.insert(index);
                continue;
            }
            report.diagnostics.push(error(map, carrier, format!("conservative bounds touch or overlap solid:{}; keep the full water path clear of other brushes and water paths", other.id)));
            return Ok(());
        }
        for (terrain, &bounds_other) in map.terrains.iter().zip(&terrains) {
            if touches(bounds, bounds_other) {
                report.diagnostics.push(error(
                    map,
                    carrier,
                    format!(
                        "conservative terrain bounds touch or overlap solid:{}",
                        terrain.solid
                    ),
                ));
                return Ok(());
            }
        }

        check_world_leaves(map, carrier, tree, &contacts, report, control)?;
        if report.has_errors() {
            break;
        }
    }
    Ok(())
}

fn check_world_leaves(
    map: &Map,
    carrier: Carrier,
    tree: &crate::tree::Tree,
    contacts: &BTreeSet<usize>,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    let bounds = carrier.bounds;
    let center = (bounds.0 + bounds.1) * 0.5;
    let extent = (bounds.1 - bounds.0) * 0.5;
    let mut pending = vec![0];
    while let Some(index) = pending.pop() {
        control.checkpoint()?;
        let node = &tree.nodes[index];
        if let Some((plane, children)) = node.split {
            let plane = map.planes.get(plane);
            let distance = plane.distance(center);
            let radius = plane.normal.abs().dot(extent);
            if distance + radius >= -GEOMETRY_EPSILON {
                pending.push(children[0]);
            }
            if distance - radius <= GEOMETRY_EPSILON {
                pending.push(children[1]);
            }
        } else if node.contents != contents::EMPTY {
            if node.contents == contents::SOLID
                && node.brushes.iter().any(|i| contacts.contains(i))
                && boundary_contact(bounds, node.volume.bounds())
            {
                continue;
            }
            report.diagnostics.push(error(map, carrier, "the full water path must fit dry open world space; conservative world-leaf bounds touch unsupported contents"));
            return Ok(());
        }
    }
    Ok(())
}

pub(crate) fn model_index(carrier: Carrier, models: &[Model]) -> Result<usize, String> {
    let mut indices = models
        .iter()
        .enumerate()
        .filter(|(_, model)| model.entity == carrier.entity);
    let (index, _) = indices
        .next()
        .ok_or("water volume is missing its inline model")?;
    if index == 0 || indices.next().is_some() {
        return Err("water volume requires one uniquely owned non-world inline model".into());
    }
    Ok(index)
}

pub(crate) fn admit_models(map: &Map, models: &[Model], report: &mut Report) {
    for &carrier in map.water_analogs.values() {
        if let Err(message) = check_model(map, carrier, models) {
            report.diagnostics.push(error(map, carrier, message));
        }
    }
}

fn check_model(map: &Map, carrier: Carrier, models: &[Model]) -> Result<(), String> {
    let model = &models[model_index(carrier, models)?];
    let mut occupied = Vec::new();
    for index in model.tree.preorder() {
        let node = &model.tree.nodes[index];
        if node.split.is_some() {
            continue;
        }
        if node.contents == contents::SOLID && node.brushes == [carrier.brush] {
            occupied.push(index);
        } else if node.contents != contents::EMPTY || !node.brushes.is_empty() {
            return Err("water volume requires uniquely owned ordinary solid interior and empty exterior leaves".into());
        }
    }
    if occupied.len() != 1 {
        return Err("water volume requires exactly one occupied inline leaf".into());
    }
    match (carrier.rendered_top(map), model.faces.as_slice()) {
        (None, []) => {}
        (Some(side), [a, b]) => {
            let (upper, lower) = if a.plane == side.plane {
                (a, b)
            } else {
                (b, a)
            };
            if upper.plane != side.plane
                || upper.texinfo != side.texinfo
                || lower.plane != (side.plane ^ 1)
                || map.water_bottom_texinfos.get(&side.texinfo) != Some(&lower.texinfo)
                || upper.node.is_none()
                || upper.node != lower.node
                || lower.leaves != occupied
            {
                return Err(
                    "water faces must share one split and face opposite sides of the top plane"
                        .into(),
                );
            }
        }
        _ => return Err("water volume requires exactly one face pair for each visible top".into()),
    }
    if model
        .tree
        .brush_leaves(&map.brushes[carrier.brush], &map.planes)?
        != occupied
    {
        return Err(
            "water box brush references must belong only to its occupied inline leaf".into(),
        );
    }
    Ok(())
}

pub(crate) fn leaf_contents(map: &Map, entity: usize, contents: i32) -> i32 {
    if map.water_analogs.contains_key(&entity) && contents == contents::SOLID {
        contents::WATER
    } else {
        contents
    }
}

pub(crate) fn brush_contents(map: &Map, brush: usize, contents: i32) -> i32 {
    if map.water_analogs.contains_key(&map.brushes[brush].entity) {
        contents::WATER
    } else {
        contents
    }
}
