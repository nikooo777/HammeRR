use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use source_formats::vmf::Solid;

use crate::{BrushGeometry, Document, EditError, ObjectId, Plane, Transaction, subobject};

pub const MAX_BRUSHES: usize = 16;
pub const MAX_PROOF_FRAGMENTS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inheritance {
    pub side: u32,
    pub source_solid: u32,
    pub source_side: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Result {
    pub sources: Vec<u32>,
    pub solid: u32,
    pub object: ObjectId,
    pub removed: Vec<u32>,
    pub faces: Vec<Inheritance>,
    pub side_mapping: BTreeMap<u32, Vec<u32>>,
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

fn owner_key(owner: ObjectId) -> Option<u32> {
    match owner {
        ObjectId::Solid(_) => None,
        ObjectId::Entity(id) => Some(id),
    }
}

fn opposite(plane: Plane) -> Plane {
    Plane {
        normal: -plane.normal,
        dist: -plane.dist,
    }
}

fn geometry(planes: &[Plane]) -> std::result::Result<BrushGeometry, EditError> {
    let geometry = BrushGeometry::from_planes_strict(planes)
        .map_err(|error| invalid(format!("Cannot prove merge coverage: {error}")))?;
    let vertices = geometry.faces.iter().flat_map(|face| &face.vertices);
    let center = vertices.clone().copied().sum::<DVec3>() / vertices.count() as f64;
    if geometry.faces.len() > subobject::MAX_SIDES
        || !center.is_finite()
        || planes.iter().any(|plane| plane.distance_to(center) >= 0.0)
    {
        return Err(invalid(
            "Merge coverage requires a clear interior and at most 64 faces per fragment",
        ));
    }
    Ok(geometry)
}

fn contains(plane: Plane, shape: &BrushGeometry) -> bool {
    if let Some(face) = shape
        .faces
        .iter()
        .find(|face| face.plane.normal == plane.normal)
    {
        return face.plane.dist <= plane.dist;
    }
    shape
        .faces
        .iter()
        .flat_map(|face| &face.vertices)
        .all(|point| plane.distance_to(*point) <= 0.0)
}

fn half(shape: &BrushGeometry, plane: Plane) -> std::result::Result<BrushGeometry, EditError> {
    let mut planes = shape
        .faces
        .iter()
        .map(|face| face.plane)
        .collect::<Vec<_>>();
    planes.push(plane);
    let part = geometry(&planes)?;
    if !part.faces.iter().any(|face| face.plane == plane) {
        return Err(invalid(
            "Cannot prove merge coverage at a degenerate intersection",
        ));
    }
    Ok(part)
}

fn check_coverage(hull: &[Plane], inputs: &[BrushGeometry]) -> std::result::Result<(), EditError> {
    let mut remainder = vec![geometry(hull)?];
    for source in inputs {
        let mut next = Vec::new();
        for mut part in remainder {
            for face in &source.faces {
                if contains(face.plane, &part) {
                    continue;
                }
                if next.len() == MAX_PROOF_FRAGMENTS {
                    return Err(invalid(
                        "Merge coverage proof exceeds 256 fragments; reduce the selection",
                    ));
                }
                let outside = opposite(face.plane);
                if contains(outside, &part) {
                    next.push(part);
                    break;
                }
                next.push(half(&part, outside)?);
                part = half(&part, face.plane)?;
            }
        }
        remainder = next;
        if remainder.is_empty() {
            return Ok(());
        }
    }
    Err(not_one_shape())
}

fn not_one_shape() -> EditError {
    invalid(
        "These brushes do not form one convex shape without gaps. Brushes at odd angles can have tiny gaps that are too small to see",
    )
}

fn plan(document: &Document, sources: &[u32]) -> std::result::Result<(Solid, Result), EditError> {
    let ids = sources.iter().copied().collect::<BTreeSet<_>>();
    if !(2..=MAX_BRUSHES).contains(&sources.len()) || ids.len() != sources.len() {
        return Err(invalid("Choose between 2 and 16 distinct brushes to merge"));
    }
    let mut inputs = Vec::new();
    let mut shapes = Vec::new();
    let mut expected_owner = None;
    let mut side_mapping = BTreeMap::new();
    for id in &ids {
        let (owner, solid) = subobject::solid(document, *id)?;
        if inputs.is_empty() {
            expected_owner = owner_key(owner);
        } else if expected_owner != owner_key(owner) {
            return Err(invalid(
                "Merge world brushes together or brushes belonging to one entity; mixed owners are unsupported",
            ));
        }
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            return Err(invalid(format!(
                "Brush {id}: merging displacements is unsupported"
            )));
        }
        crate::brush::precise::ensure_editable(solid)?;
        subobject::topology(solid)?;
        let mut planes = Vec::new();
        for side in &solid.sides {
            if side_mapping.insert(side.id, Vec::new()).is_some() {
                return Err(invalid(
                    "Source brushes have duplicate face IDs; repair them before merging",
                ));
            }
            planes.push(Plane::from_points(side.plane.0).unwrap());
        }
        let shape = geometry(&planes)?;
        if shape.faces.len() != planes.len() {
            return Err(invalid(format!(
                "Brush {id}: cannot prove coverage of every face"
            )));
        }
        shapes.push(shape);
        inputs.push((owner, solid));
    }
    let (owner, first) = inputs[0];
    let liquid = crate::liquid::Overrides::from_solid(first).map_err(invalid)?;
    for (_, solid) in &inputs[1..] {
        if crate::liquid::Overrides::from_solid(solid).map_err(invalid)? != liquid {
            return Err(invalid(format!(
                "Brushes {} and {} have different liquid overrides. Match or remove the overrides before merging",
                first.id, solid.id
            )));
        }
    }
    let mut merged = first.clone();
    let precise = inputs
        .iter()
        .any(|(_, solid)| crate::brush::has_precise_vertices(solid));
    merged.sides.clear();
    let mut planes: Vec<Plane> = Vec::new();
    let mut faces = Vec::new();
    for (_, solid) in &inputs {
        let mut sides = solid.sides.iter().collect::<Vec<_>>();
        sides.sort_by_key(|side| side.id);
        for side in sides {
            let plane = Plane::from_points(side.plane.0).unwrap();
            if !shapes.iter().all(|shape| contains(plane, shape)) {
                continue;
            }
            if let Some(index) = planes.iter().position(|existing| *existing == plane) {
                side_mapping
                    .get_mut(&side.id)
                    .unwrap()
                    .push(merged.sides[index].id);
                continue;
            }
            side_mapping.get_mut(&side.id).unwrap().push(side.id);
            planes.push(plane);
            merged.sides.push(side.clone());
            faces.push(Inheritance {
                side: side.id,
                source_solid: solid.id,
                source_side: side.id,
            });
        }
    }
    geometry(&planes).map_err(|_| not_one_shape())?;
    crate::brush::refresh_precise(&mut merged, precise)?;
    subobject::topology(&merged).map_err(|error| {
        invalid(format!(
            "The brush union is not a supported convex solid: {error}"
        ))
    })?;
    check_coverage(&planes, &shapes)?;
    let sources = ids.into_iter().collect::<Vec<_>>();
    let removed = sources[1..].to_vec();
    let result = Result {
        sources,
        solid: merged.id,
        object: owner,
        removed,
        faces,
        side_mapping,
    };
    Ok((merged, result))
}

pub fn merge(tx: &mut Transaction, sources: &[u32]) -> std::result::Result<Result, EditError> {
    let (merged, result) = plan(tx.document(), sources)?;
    crate::overlay_bindings::remap_merge(tx, &result.side_mapping, &merged)?;
    match result.object {
        ObjectId::Solid(id) => {
            *tx.solid_mut(id)? = merged;
            for source in &result.removed {
                tx.remove(ObjectId::Solid(*source))?;
            }
        }
        ObjectId::Entity(id) => {
            let entity = tx.entity_mut(id)?;
            let index = entity
                .solids
                .iter()
                .position(|solid| solid.id == result.solid)
                .unwrap();
            entity.solids[index] = merged;
            entity
                .solids
                .retain(|solid| !result.removed.contains(&solid.id));
        }
    }
    Ok(result)
}
