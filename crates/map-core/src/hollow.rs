use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use source_formats::vmf::Solid;

use crate::surface::FaceId;
use crate::{Document, EditError, ObjectId, Plane, Transaction, clip, subobject};

pub const MAX_BRUSHES: usize = 16;
pub const MAX_PARTS: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub thickness: f64,
    pub outward: bool,
    pub open_faces: BTreeSet<FaceId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Result {
    pub objects: Vec<ObjectId>,
    pub brushes: Vec<u32>,
    pub sources: usize,
    pub cavities: Vec<Cavity>,
    pub side_mapping: BTreeMap<u32, Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cavity {
    pub source: u32,
    pub center: DVec3,
    pub single_opening: Option<DVec3>,
    pub mins: DVec3,
    pub maxs: DVec3,
}

struct Shell {
    owner: ObjectId,
    source: u32,
    parts: Vec<Solid>,
    cavity: Cavity,
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

pub fn source_ids(
    document: &Document,
    ids: &[ObjectId],
) -> std::result::Result<BTreeSet<u32>, EditError> {
    let mut sources = BTreeSet::new();
    for id in ids {
        match id {
            ObjectId::Solid(id) => {
                sources.insert(*id);
            }
            ObjectId::Entity(id) => {
                let entity = document
                    .entity(*id)
                    .ok_or(EditError::NotFound(ObjectId::Entity(*id)))?;
                if entity.solids.is_empty() {
                    return Err(invalid("Select brushes or brush entities to hollow"));
                }
                sources.extend(entity.solids.iter().map(|solid| solid.id));
            }
        }
    }
    if sources.is_empty() || sources.len() > MAX_BRUSHES {
        return Err(invalid("Hollow between 1 and 16 brushes at a time"));
    }
    Ok(sources)
}

fn opposite_rings(a: &[DVec3], b: &[DVec3]) -> bool {
    let same = |p: DVec3, q: DVec3| p.distance_squared(q) < subobject::EPSILON.powi(2);
    if a.len() < 3 || a.len() != b.len() {
        return false;
    }
    let Some(start) = b.iter().position(|&point| same(point, a[0])) else {
        return false;
    };
    a.iter()
        .enumerate()
        .all(|(i, &point)| same(point, b[(start + b.len() - i) % b.len()]))
}

pub fn shared_openings(
    document: &Document,
    ids: &[ObjectId],
) -> std::result::Result<BTreeSet<FaceId>, EditError> {
    let mut rings = Vec::new();
    for solid in source_ids(document, ids)? {
        let shape = subobject::topology(subobject::solid(document, solid)?.1)?;
        for face in shape.faces {
            let points = face
                .vertices
                .iter()
                .map(|&i| shape.vertices[i].position)
                .collect::<Vec<_>>();
            rings.push((
                FaceId {
                    solid,
                    side: face.side,
                },
                points,
            ));
        }
    }
    let mut openings = BTreeSet::new();
    for (index, (a, first)) in rings.iter().enumerate() {
        for (b, second) in &rings[index + 1..] {
            if a.solid == b.solid || !opposite_rings(first, second) {
                continue;
            }
            for &face in [a, b] {
                if !openings.insert(face) {
                    return Err(invalid(format!(
                        "Brush {} face {} matches more than one neighbor. Select one neighbor.",
                        face.solid, face.side
                    )));
                }
            }
        }
    }
    if openings.is_empty() {
        return Err(invalid(
            "No shared faces. Match the full outlines or choose the openings manually.",
        ));
    }
    Ok(openings)
}

fn plan(
    document: &Document,
    ids: &[ObjectId],
    spec: &Spec,
) -> std::result::Result<Vec<Shell>, EditError> {
    if !spec.thickness.is_finite() || !(0.125..=4096.0).contains(&spec.thickness) {
        return Err(invalid(
            "Wall thickness must be between 0.125 and 4096 units",
        ));
    }
    let sources = source_ids(document, ids)?;
    if spec.open_faces.len() > MAX_BRUSHES * subobject::MAX_SIDES {
        return Err(invalid("Too many opening faces"));
    }
    for face in &spec.open_faces {
        if !sources.contains(&face.solid)
            || !subobject::solid(document, face.solid)?
                .1
                .sides
                .iter()
                .any(|side| side.id == face.side)
        {
            return Err(invalid(format!(
                "Opening face {} must belong to selected brush {}",
                face.side, face.solid
            )));
        }
    }
    let mut shells = Vec::new();
    let mut total = 0;
    for id in sources {
        let (owner, source) = subobject::solid(document, id)?;
        subobject::topology(source)?;
        let openings = spec
            .open_faces
            .iter()
            .filter(|face| face.solid == id)
            .map(|face| face.side)
            .collect::<BTreeSet<_>>();
        let walls = source.sides.len() - openings.len();
        if walls == 0 {
            return Err(invalid(format!("Brush {id}: keep at least one wall")));
        }
        if total + walls > MAX_PARTS {
            return Err(invalid(
                "Hollowing would create more than 256 wall brushes; use a smaller selection",
            ));
        }
        if source.sides.iter().any(|side| side.displacement.is_some()) {
            return Err(invalid(format!(
                "Brush {id} has displacements; hollowing is unsupported"
            )));
        }
        let mut outer = source.clone();
        let mut inner = source.clone();
        let precise_outer = crate::brush::prepare_precise_edit(&mut outer)?;
        let precise_inner = crate::brush::prepare_precise_edit(&mut inner)?;
        for (index, side) in source.sides.iter().enumerate() {
            if openings.contains(&side.id) {
                continue;
            }
            let plane = Plane::from_points(side.plane.0).unwrap();
            if spec.outward {
                outer.sides[index].plane.0 = clip::plane_points(Plane {
                    dist: plane.dist + spec.thickness,
                    ..plane
                });
            } else {
                inner.sides[index].plane.0 = clip::plane_points(Plane {
                    dist: plane.dist - spec.thickness,
                    ..plane
                });
            }
        }
        crate::brush::refresh_precise(&mut outer, precise_outer)?;
        crate::brush::refresh_precise(&mut inner, precise_inner)?;
        let inner_shape = subobject::topology(&inner).map_err(|_| {
            invalid(format!(
                "Brush {id} is too small for walls this thick. Use a smaller thickness or build the walls outside"
            ))
        })?;
        let center = inner_shape
            .vertices
            .iter()
            .map(|vertex| vertex.position)
            .sum::<DVec3>()
            / inner_shape.vertices.len() as f64;
        let (mins, maxs) = inner_shape
            .vertices
            .iter()
            .fold((DVec3::MAX, DVec3::MIN), |(mins, maxs), vertex| {
                (mins.min(vertex.position), maxs.max(vertex.position))
            });
        let single_opening = if openings.len() == 1 {
            let face = inner_shape
                .faces
                .iter()
                .find(|face| openings.contains(&face.side))
                .ok_or_else(|| invalid(format!("Brush {id} lost its opening")))?;
            Some(inner_shape.face_center(face))
        } else {
            None
        };
        let cavity = Cavity {
            source: id,
            center,
            single_opening,
            mins,
            maxs,
        };
        subobject::topology(&outer)?;
        let mut remainder = outer;
        let mut parts = Vec::new();
        for side in &inner.sides {
            if openings.contains(&side.id) {
                continue;
            }
            let plane = Plane::from_points(side.plane.0).unwrap();
            let mut part = clip::half(
                &remainder,
                Plane {
                    normal: -plane.normal,
                    dist: -plane.dist,
                },
                &side.material,
            )?;
            inherit_cap(&mut part, side)?;
            parts.push(part);
            remainder = clip::half(&remainder, plane, &side.material)?;
            inherit_cap(&mut remainder, side)?;
        }
        total += parts.len();
        if total > MAX_PARTS {
            return Err(invalid(
                "Hollowing would create more than 256 wall brushes; use a smaller selection",
            ));
        }
        shells.push(Shell {
            owner,
            source: id,
            parts,
            cavity,
        });
    }
    Ok(shells)
}

fn inherit_cap(
    solid: &mut Solid,
    source: &source_formats::vmf::Side,
) -> std::result::Result<(), EditError> {
    let cap = solid.sides.last_mut().unwrap();
    *cap = crate::brush::precise::inherit_surface(source, cap)?;
    cap.id = 0;
    Ok(())
}

pub fn hollow(
    tx: &mut Transaction,
    ids: &[ObjectId],
    spec: &Spec,
) -> std::result::Result<Result, EditError> {
    let shells = plan(tx.document(), ids, spec)?;
    let mut result = Result {
        objects: Vec::new(),
        brushes: Vec::new(),
        sources: shells.len(),
        cavities: Vec::new(),
        side_mapping: BTreeMap::new(),
    };
    for mut shell in shells {
        let (_, source) = subobject::solid(tx.document(), shell.source)?;
        for side in &source.sides {
            if side.id == 0 || result.side_mapping.insert(side.id, Vec::new()).is_some() {
                return Err(invalid("Hollow requires distinct, nonzero source face IDs"));
            }
        }
        result.cavities.push(shell.cavity);
        for (index, part) in shell.parts.iter_mut().enumerate() {
            if index > 0 {
                part.id = tx.new_object_id()?;
            }
            for side in &mut part.sides {
                let original = side.id;
                if index > 0 || original == 0 {
                    side.id = tx.new_side_id()?;
                }
                if original != 0 {
                    result
                        .side_mapping
                        .get_mut(&original)
                        .unwrap()
                        .push(side.id);
                }
            }
            subobject::topology(part)?;
            result.brushes.push(part.id);
        }
        match shell.owner {
            ObjectId::Solid(id) => {
                *tx.solid_mut(id)? = shell.parts.remove(0);
                result.objects.push(shell.owner);
                for part in shell.parts {
                    result.objects.push(tx.add_solid(part)?);
                }
            }
            ObjectId::Entity(id) => {
                let entity = tx.entity_mut(id)?;
                let index = entity
                    .solids
                    .iter()
                    .position(|solid| solid.id == shell.source)
                    .unwrap();
                entity.solids.splice(index..=index, shell.parts);
                result.objects.push(shell.owner);
            }
        }
    }
    crate::overlay_bindings::remap(tx, &result.side_mapping)?;
    result.objects.sort();
    result.objects.dedup();
    Ok(result)
}
