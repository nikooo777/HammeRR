use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use source_formats::bsp::{contents, surf};
use source_formats::vmf::Entity;

use crate::brush_model_pose::{Pose, component, initial_offset, initial_rotation};
use crate::emit::Model;
use crate::map::{MAX_COMPILE_COORD, Map};
use crate::{Control, Diagnostic, PhysicsMode, Report};

#[derive(Clone, Copy)]
pub struct StationaryWater {
    pub classname: &'static str,
    position_key: &'static str,
}

impl StationaryWater {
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

pub const WATER_ANALOG_CLASSNAME: &str = StationaryWater::ANALOG.classname;
pub const WATER_ANALOG_DEFAULTS: [(&str, &str); 3] = StationaryWater::ANALOG.defaults();

const GEOMETRY_EPSILON: f64 = 1e-6;
const MAX_FIELD_BYTES: usize = 128;
pub(crate) const MAX_CARRIERS: usize = 2;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Carrier {
    pub entity: usize,
    pub brush: usize,
}

pub(crate) fn declared(entity: &Entity) -> Option<StationaryWater> {
    entity
        .properties
        .get_all("classname")
        .find_map(StationaryWater::for_class)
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

pub(crate) fn source_fields(entity: &Entity, kind: StationaryWater) -> Result<(), String> {
    if entity.solids.len() != 1 || entity.solids[0].hidden {
        return Err("one visible cuboid brush with no hidden children is required".into());
    }
    if entity.solids[0].sides.len() != 6 {
        return Err("exactly six source sides are required for the stationary cuboid".into());
    }
    if entity.solids[0]
        .sides
        .iter()
        .any(|side| side.displacement.is_some())
    {
        return Err("terrain is unsupported in a stationary water volume".into());
    }
    if !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|connections| !connections.is_empty())
    {
        return Err(
            "runtime blocks and outputs are unsupported for a stationary water volume".into(),
        );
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
            field if field == "spawnflags" || field.eq_ignore_ascii_case(kind.position_key) => {
                if !zero(value, 1) {
                    return Err(format!("set {key} to 0 for stationary water"));
                }
            }
            "targetname" | "hammerid" => {}
            _ => return Err(format!("unsupported stationary-volume field {key}")),
        }
    }
    if !keys.contains("origin") {
        return Err("an explicit finite origin is required".into());
    }
    Ok(())
}

pub(crate) fn check_box(geometry: &map_core::BrushGeometry) -> Result<(), String> {
    geometry
        .check_axis_aligned_cuboid(GEOMETRY_EPSILON)
        .map_err(str::to_owned)
}

pub(crate) fn admit_source(entity: &Entity, kind: StationaryWater, report: &mut Report) -> bool {
    let result = source_fields(entity, kind).and_then(|()| {
        let geometry = crate::map::origins::checked_geometry(&entity.solids[0], report)
            .ok_or("the cuboid geometry is invalid")?;
        check_box(&geometry)
    });
    match result {
        Ok(()) => true,
        Err(message) => {
            report.diagnostics.push(diagnostic(
                kind.classname,
                entity.id,
                entity.origin(),
                message,
            ));
            false
        }
    }
}

pub(crate) fn check_material(
    previous: &mut Option<usize>,
    index: usize,
    material: &crate::materials::MaterialInfo,
) -> Result<(), String> {
    if !material.found
        || material.contents != contents::SOLID
        || material.draws
        || material.hint
        || material.skip
        || material.surface != (surf::NODRAW | surf::NOLIGHT)
        || !material.unsupported_flags.is_empty()
    {
        return Err(format!(
            "material {} must be a found ordinary SOLID nodraw material without unsupported compile flags",
            material.name
        ));
    }
    if previous.replace(index).is_some_and(|other| other != index) {
        return Err("one uniform ordinary SOLID nodraw material is required".into());
    }
    Ok(())
}

pub(crate) fn admit_carrier(map: &mut Map, entity: usize, report: &mut Report) {
    let owner = &map.entities[entity];
    let result: Result<Carrier, String> = (|| {
        if map.water_analogs.len() >= MAX_CARRIERS {
            return Err(format!(
                "at most {MAX_CARRIERS} retained stationary water volumes are supported"
            ));
        }
        let &[brush] = owner.brushes.as_slice() else {
            return Err("one compiled ordinary SOLID cuboid is required".into());
        };
        let geometry = &map.brushes[brush];
        if geometry.contents != contents::SOLID {
            return Err("the cuboid requires ordinary SOLID nodraw materials".into());
        }
        let native_mins = geometry.mins.as_vec3();
        let native_maxs = geometry.maxs.as_vec3();
        if !native_maxs.cmpgt(native_mins).all() {
            return Err("cuboid bounds collapse in native float coordinates".into());
        }
        let mut material_id = None;
        for side in geometry.sides.iter().filter(|side| !side.bevel) {
            let material = map.materials.get(side.material);
            check_material(&mut material_id, side.material, material)?;
        }
        Ok(Carrier { entity, brush })
    })();
    match result {
        Ok(carrier) => map.water_analogs.push(carrier),
        Err(message) => report.diagnostics.push(diagnostic(
            &owner.classname,
            owner.id,
            owner.origin,
            message,
        )),
    }
}

pub(crate) fn admit_mode(map: &Map, physics: PhysicsMode, report: &mut Report) {
    for &carrier in &map.water_analogs {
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
    for &carrier in &map.water_analogs {
        control.checkpoint()?;
        admit_carrier_world(map, carrier, tree, &seal, report, control)?;
    }
    Ok(())
}

fn admit_carrier_world(
    map: &Map,
    carrier: Carrier,
    tree: &crate::tree::Tree,
    seal: &BTreeSet<u32>,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    let brush = &map.brushes[carrier.brush];
    let Some(origin) = map.entities[carrier.entity].origin else {
        report.diagnostics.push(error(
            map,
            carrier,
            "the admitted carrier lost its explicit origin",
        ));
        return Ok(());
    };
    let bounds = match stationary_bounds(origin, brush.mins, brush.maxs) {
        Ok(bounds) => bounds,
        Err(message) => {
            report.diagnostics.push(error(map, carrier, message));
            return Ok(());
        }
    };
    let mut contacts = BTreeSet::new();
    let mut poses = BTreeMap::<usize, Pose>::new();
    for (index, other) in map.brushes.iter().enumerate() {
        control.checkpoint()?;
        if index == carrier.brush {
            continue;
        }
        if other.contents & (contents::WATER | contents::SLIME) != 0
            && (other.entity != 0 || !other.structural())
        {
            report.diagnostics.push(error(
                map,
                carrier,
                format!(
                    "nonstructural WATER or SLIME brush solid:{} cannot be combined with stationary water volumes",
                    other.id
                ),
            ));
            return Ok(());
        }
        let other_bounds = if other.entity == 0 {
            stationary_bounds(DVec3::ZERO, other.mins, other.maxs)
        } else {
            let entity = &map.entities[other.entity];
            let pose = if let Some(pose) = poses.get(&other.entity) {
                Ok(*pose)
            } else {
                initial_rotation(&entity.classname, &entity.properties).and_then(|rotation| {
                    let offset = if rotation.is_some() {
                        initial_offset(&entity.properties)?
                    } else {
                        entity.origin.unwrap_or(DVec3::ZERO)
                    };
                    let pose = Pose { offset, rotation };
                    poses.insert(other.entity, pose);
                    Ok(pose)
                })
            };
            pose.and_then(|pose| conservative_bounds(pose, other.mins, other.maxs))
        };
        let other_bounds = match other_bounds {
            Ok(bounds) => bounds,
            Err(message) => {
                report.diagnostics.push(error(
                    map,
                    carrier,
                    format!(
                        "cannot establish initial bounds for entity:{}: {message}",
                        map.entities[other.entity].id
                    ),
                ));
                return Ok(());
            }
        };
        if touches(bounds, other_bounds) {
            if seal.contains(&other.id) && boundary_contact(bounds, other_bounds) {
                contacts.insert(index);
                continue;
            }
            report.diagnostics.push(error(map, carrier, format!("conservative bounds touch or overlap solid:{}; keep the stationary water cuboid disjoint from other initial brush geometry", other.id)));
            return Ok(());
        }
    }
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
            report.diagnostics.push(error(map, carrier, "the complete cuboid must fit dry open world space; conservative world-leaf bounds touch unsupported contents"));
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
        .ok_or("stationary water volume is missing its inline model")?;
    if index == 0 || indices.next().is_some() {
        return Err(
            "stationary water volume requires one uniquely owned non-world inline model".into(),
        );
    }
    Ok(index)
}

pub(crate) fn admit_models(map: &Map, models: &[Model], report: &mut Report) {
    for &carrier in &map.water_analogs {
        if let Err(message) = check_model(map, carrier, models) {
            report.diagnostics.push(error(map, carrier, message));
        }
    }
}

fn check_model(map: &Map, carrier: Carrier, models: &[Model]) -> Result<(), String> {
    let model = &models[model_index(carrier, models)?];
    if !model.faces.is_empty() {
        return Err("stationary water volume must have no rendered faces".into());
    }
    let mut occupied = Vec::new();
    for index in model.tree.preorder() {
        let node = &model.tree.nodes[index];
        if node.split.is_some() {
            continue;
        }
        if node.contents == contents::SOLID && node.brushes == [carrier.brush] {
            occupied.push(index);
        } else if node.contents != contents::EMPTY || !node.brushes.is_empty() {
            return Err("stationary water volume requires uniquely owned ordinary solid interior and empty exterior leaves".into());
        }
    }
    if occupied.len() != 1 {
        return Err("stationary water volume requires exactly one occupied inline leaf".into());
    }
    if model
        .tree
        .brush_leaves(&map.brushes[carrier.brush], &map.planes)?
        != occupied
    {
        return Err(
            "stationary water brush references must belong only to its occupied inline leaf".into(),
        );
    }
    Ok(())
}

pub(crate) fn leaf_contents(map: &Map, entity: usize, contents: i32) -> i32 {
    if map
        .water_analogs
        .iter()
        .any(|carrier| carrier.entity == entity)
        && contents == contents::SOLID
    {
        contents::WATER
    } else {
        contents
    }
}

pub(crate) fn brush_contents(map: &Map, brush: usize, contents: i32) -> i32 {
    if map
        .water_analogs
        .iter()
        .any(|carrier| carrier.brush == brush)
    {
        contents::WATER
    } else {
        contents
    }
}
