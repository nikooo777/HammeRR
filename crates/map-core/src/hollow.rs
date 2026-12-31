use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use source_formats::vmf::Solid;

use crate::surface::FaceId;
use crate::{Document, EditError, ObjectId, Plane, Transaction, clip, subobject};

mod passages;
pub use passages::{Passage, PassageSize, Passages, corridor, corridor_walls};

pub const MAX_BRUSHES: usize = 16;
pub const MAX_PARTS: usize = 256;
const AXIS_EPSILON: f64 = 1e-12;

#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub thickness: f64,
    pub outward: bool,
    pub open_faces: BTreeSet<FaceId>,
    pub passages: Option<Passages>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Result {
    pub objects: Vec<ObjectId>,
    pub brushes: Vec<u32>,
    pub interior: Vec<(FaceId, Interior)>,
    pub sources: usize,
    pub cavities: Vec<Cavity>,
    pub passages: Vec<Passage>,
    pub side_mapping: BTreeMap<u32, Vec<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interior {
    Floor,
    Ceiling,
    Wall,
    Slope,
}

impl Interior {
    fn from_normal(normal: DVec3) -> Self {
        if normal.z.abs() <= AXIS_EPSILON {
            Self::Wall
        } else if normal.truncate().length() > AXIS_EPSILON {
            Self::Slope
        } else if normal.z > 0.0 {
            Self::Floor
        } else {
            Self::Ceiling
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cavity {
    pub source: u32,
    pub center: DVec3,
    pub openings: Vec<Opening>,
    pub mins: DVec3,
    pub maxs: DVec3,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub side: u32,
    pub center: DVec3,
    pub to_brush: Option<u32>,
}

struct Shell {
    owner: ObjectId,
    source: u32,
    parts: Vec<Solid>,
    interior: BTreeMap<usize, (usize, Interior)>,
    cavity: Cavity,
}

struct Source<'a> {
    owner: ObjectId,
    solid: &'a Solid,
    faces: Vec<SourceFace>,
}

struct SourceFace {
    id: FaceId,
    plane: Plane,
    ring: Vec<DVec3>,
}

fn face_ring(shape: &subobject::Topology, face: &subobject::Face) -> Vec<DVec3> {
    face.vertices
        .iter()
        .map(|&i| shape.vertices[i].position)
        .collect()
}

fn meets_cavity(piece: &Solid, cap: usize, ring: &[DVec3]) -> std::result::Result<bool, EditError> {
    let epsilon = subobject::roundoff_tolerance(crate::plane::BASE_WINDING_EXTENT);
    let mut overlap = ring.to_vec();
    for (index, side) in piece.sides.iter().enumerate() {
        if index != cap {
            let plane = Plane::from_points(side.plane.0)
                .ok_or_else(|| invalid("Invalid wall plane in the hollow result"))?;
            overlap = plane.clip_behind_with_epsilon(&overlap, epsilon);
            if overlap.len() < 3 {
                return Ok(false);
            }
        }
    }
    Ok(overlap[1..].windows(2).any(|pair| {
        let a = pair[0] - overlap[0];
        let b = pair[1] - overlap[0];
        a.cross(b).length() > epsilon * a.length().max(b.length())
    }))
}

fn source(document: &Document, id: u32) -> std::result::Result<Source<'_>, EditError> {
    let (owner, solid) = subobject::solid(document, id)?;
    let shape = subobject::topology(solid)?;
    let faces = shape
        .faces
        .iter()
        .map(|face| {
            let side = solid
                .sides
                .iter()
                .find(|side| side.id == face.side)
                .unwrap();
            SourceFace {
                id: FaceId {
                    solid: id,
                    side: face.side,
                },
                plane: Plane::from_points(side.plane.0).unwrap(),
                ring: face_ring(&shape, face),
            }
        })
        .collect();
    Ok(Source {
        owner,
        solid,
        faces,
    })
}

fn sources<'a>(
    document: &'a Document,
    ids: &[ObjectId],
) -> std::result::Result<Vec<Source<'a>>, EditError> {
    source_ids(document, ids)?
        .into_iter()
        .map(|id| source(document, id))
        .collect()
}

fn require_flat_faces(solid: &Solid) -> std::result::Result<(), EditError> {
    if solid.sides.iter().any(|side| side.displacement.is_some()) {
        return Err(invalid(format!(
            "Brush {} has displacements. Select a brush with flat faces.",
            solid.id
        )));
    }
    Ok(())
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
    let rings = sources(document, ids)?
        .into_iter()
        .flat_map(|source| source.faces)
        .collect::<Vec<_>>();
    let mut openings = BTreeSet::new();
    for (index, a) in rings.iter().enumerate() {
        for b in &rings[index + 1..] {
            if a.id.solid == b.id.solid || !opposite_rings(&a.ring, &b.ring) {
                continue;
            }
            for face in [a.id, b.id] {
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
) -> std::result::Result<(Vec<Shell>, Vec<Passage>), EditError> {
    if !spec.thickness.is_finite() || !(0.125..=4096.0).contains(&spec.thickness) {
        return Err(invalid(
            "Wall thickness must be between 0.125 and 4096 units",
        ));
    }
    let sources = sources(document, ids)?;
    if spec.open_faces.len() > MAX_BRUSHES * subobject::MAX_SIDES {
        return Err(invalid("Too many opening faces"));
    }
    for face in &spec.open_faces {
        if !sources
            .iter()
            .any(|source| source.faces.iter().any(|f| f.id == *face))
        {
            return Err(invalid(format!(
                "Opening face {} must belong to selected brush {}",
                face.side, face.solid
            )));
        }
    }
    let passages = match &spec.passages {
        Some(settings) => passages::plan(&sources, spec, settings)?,
        None => Vec::new(),
    };
    let mut shells = Vec::new();
    let mut total = 0;
    for Source {
        owner,
        solid: source,
        ..
    } in sources
    {
        let id = source.id;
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
        require_flat_faces(source)?;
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
        let targets = inner_shape
            .faces
            .iter()
            .filter(|face| openings.contains(&face.side))
            .map(|face| Opening {
                side: face.side,
                center: inner_shape.face_center(face),
                to_brush: None,
            })
            .chain(
                passages
                    .iter()
                    .filter_map(|p| p.opening(id, spec.thickness)),
            )
            .collect();
        let cavity = Cavity {
            source: id,
            center,
            openings: targets,
            mins,
            maxs,
        };
        if spec.outward {
            subobject::topology(&outer)?;
        }
        let mut remainder = outer;
        let mut parts = Vec::new();
        let mut interior = BTreeMap::new();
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
            let cap = inherit_cap(&mut part, side)?;
            let start = parts.len();
            passages::cut_wall(part, side, &passages, &mut parts, MAX_PARTS - total)?;
            let kind = Interior::from_normal(-plane.normal);
            let inner_face = inner_shape
                .faces
                .iter()
                .find(|face| face.side == side.id)
                .ok_or_else(|| {
                    invalid(format!("Brush {id} has no inner face for side {}", side.id))
                })?;
            let ring = face_ring(&inner_shape, inner_face);
            for (index, piece) in parts.iter().enumerate().skip(start) {
                if let Some(side) = piece.sides.iter().position(|side| side.plane == cap)
                    && meets_cavity(piece, side, &ring)?
                {
                    interior.insert(index, (side, kind));
                }
            }
            remainder = clip::half(&remainder, plane, &side.material)?;
            inherit_cap(&mut remainder, side)?;
        }
        if parts.is_empty() {
            return Err(invalid(format!("Brush {id}: the openings leave no walls")));
        }
        total += parts.len();
        shells.push(Shell {
            owner,
            source: id,
            parts,
            interior,
            cavity,
        });
    }
    Ok((shells, passages))
}

fn inherit_cap(
    solid: &mut Solid,
    source: &source_formats::vmf::Side,
) -> std::result::Result<source_formats::vmf::Plane, EditError> {
    let cap = solid.sides.last_mut().unwrap();
    *cap = crate::brush::precise::inherit_surface(source, cap)?;
    cap.id = 0;
    Ok(cap.plane)
}

pub fn hollow(
    tx: &mut Transaction,
    ids: &[ObjectId],
    spec: &Spec,
) -> std::result::Result<Result, EditError> {
    let (shells, passages) = plan(tx.document(), ids, spec)?;
    let mut result = Result {
        objects: Vec::new(),
        brushes: Vec::new(),
        interior: Vec::new(),
        sources: shells.len(),
        cavities: Vec::new(),
        passages,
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
            if let Some(&(side, kind)) = shell.interior.get(&index) {
                let face = FaceId {
                    solid: part.id,
                    side: part.sides[side].id,
                };
                result.interior.push((face, kind));
            }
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
