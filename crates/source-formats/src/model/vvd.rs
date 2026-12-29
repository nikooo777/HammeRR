use std::io;

use glam::{DAffine3, DVec3};

use super::{
    MAX_VERTICES, PreviewTangents, Vertex,
    bones::{self, MAX_SKIN_COORDINATE, VertexWeights},
    hardware::Budget,
    invalid,
    reader::{Reader, Table},
};

const HEADER_BYTES: usize = 64;
const VERTEX_BYTES: usize = 48;
const FIXUP_BYTES: usize = 12;
const TANGENT_BYTES: usize = 16;

pub struct Vertices {
    pub vertices: Vec<Vertex>,
    pub lods: usize,
    pub counts: [usize; super::MAX_LODS],
    pub tangents: Option<io::Result<Box<[[f32; 4]]>>>,
}

#[derive(Debug)]
pub struct AnimationMesh {
    vertices: Box<[AnimationVertex]>,
    tangents: PreviewTangents,
    reference_skinning: Box<[DAffine3]>,
}

#[derive(Debug)]
struct AnimationVertex {
    position: [f32; 3],
    normal: [f32; 3],
    weights: VertexWeights,
}

impl AnimationMesh {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn bone_bounds(
        &self,
        deltas: &[DAffine3],
        world: DAffine3,
    ) -> io::Result<Vec<Option<(DVec3, DVec3)>>> {
        let skinning = self.skinning(deltas)?;
        let mut bounds = vec![None::<(DVec3, DVec3)>; skinning.len()];
        for vertex in &self.vertices {
            let bind = DVec3::from_array(vertex.position.map(f64::from));
            for (bone, weight) in vertex.weights.influences() {
                if weight == 0.0 {
                    continue;
                }
                let point = world.transform_point3(skinning[bone].transform_point3(bind));
                if !point.is_finite() {
                    return Err(invalid("Animated mesh influence has a nonfinite position"));
                }
                let (low, high) = bounds[bone].get_or_insert((point, point));
                *low = low.min(point);
                *high = high.max(point);
            }
        }
        Ok(bounds)
    }

    pub fn deform(
        &self,
        deltas: &[DAffine3],
        reference_vertices: &[Vertex],
    ) -> io::Result<(Box<[Vertex]>, PreviewTangents)> {
        if self.vertices.len() != reference_vertices.len() {
            return Err(invalid(
                "Animated mesh does not match its reference vertex stream",
            ));
        }
        let skinning = self.skinning(deltas)?;
        let mut vertices = Vec::with_capacity(self.vertices.len());
        for (vertex, source) in self.vertices.iter().zip(reference_vertices) {
            let (position, normal) =
                vertex
                    .weights
                    .vertex(&skinning, vertex.position, vertex.normal)?;
            vertices.push(Vertex {
                position,
                normal,
                uv: source.uv,
            });
        }
        let tangents = self
            .tangents
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|rows| {
                self.vertices
                    .iter()
                    .zip(rows.iter())
                    .map(|(vertex, &row)| vertex.weights.tangent(&skinning, row))
                    .collect::<io::Result<Box<_>>>()
                    .map_err(|error| error.to_string())
            });
        Ok((vertices.into_boxed_slice(), tangents))
    }

    fn skinning(&self, deltas: &[DAffine3]) -> io::Result<Vec<DAffine3>> {
        if deltas.len() != self.reference_skinning.len() || !deltas.iter().all(bones::rigid) {
            return Err(invalid(
                "Animated mesh needs matching finite rigid bone transforms",
            ));
        }
        Ok(deltas
            .iter()
            .zip(self.reference_skinning.iter())
            .map(|(&delta, &bind)| delta * bind)
            .collect())
    }
}

struct Layout {
    lods: usize,
    counts: [usize; super::MAX_LODS],
    start: usize,
    fixups: Table,
}

fn layout(reader: &Reader<'_>, checksum: i32, limit: usize) -> io::Result<Layout> {
    let (lods, counts) = vertex_counts(reader, checksum, limit)?;
    let start = reader.count(56, crate::mdl::MAX_MODEL_BYTES)?;
    if start < HEADER_BYTES {
        return Err(invalid("VVD vertex stream overlaps the header"));
    }
    let size = counts[0] * VERTEX_BYTES;
    reader.bytes(start, size)?;
    let fixups = reader.table(0, 48, 52, FIXUP_BYTES, limit)?;
    if fixups.len != 0
        && (fixups.start < HEADER_BYTES
            || (fixups.start < start + size && start < fixups.start + fixups.len * FIXUP_BYTES))
    {
        return Err(invalid("VVD fixups overlap the vertex stream or header"));
    }
    Ok(Layout {
        lods,
        counts,
        start,
        fixups,
    })
}

pub fn validate_vvd(data: &[u8], checksum: i32) -> io::Result<()> {
    let reader = Reader::new(data, HEADER_BYTES)?;
    let layout = layout(&reader, checksum, MAX_VERTICES)?;
    if layout.fixups.len != 0 {
        fixed_vertex_order(&reader, &layout, true, &mut Budget::ordinary())?;
    }
    if reader.int(60)? != 0 {
        tangent_start(&reader, &layout)?;
    }
    Ok(())
}

pub fn parse(
    data: &[u8],
    checksum: i32,
    reference: Option<&[DAffine3]>,
    budget: &mut Budget<'_>,
    preview_tangents: bool,
) -> io::Result<Vertices> {
    let reader = Reader::new(data, HEADER_BYTES)?;
    let layout = layout(&reader, checksum, MAX_VERTICES)?;
    let count = layout.counts[0];
    budget.array::<usize>(count)?;
    budget.array::<Vertex>(count)?;
    budget.charge(0, layout.fixups.len)?;
    let order = fixed_vertex_order(&reader, &layout, budget.enabled(), budget)?;
    let mut vertices = Vec::with_capacity(count);
    for (work, &index) in order.iter().enumerate() {
        budget.checkpoint(work)?;
        let offset = layout.start + index * VERTEX_BYTES;
        let mut vertex = bind_vertex(&reader, offset)?;
        if let Some(transforms) = reference {
            let weights = VertexWeights::read(&reader, offset, transforms.len())?;
            (vertex.position, vertex.normal) =
                weights.vertex(transforms, vertex.position, vertex.normal)?;
        }
        vertices.push(vertex);
    }
    let tangents = preview_tangents.then(|| read_tangents(&reader, &layout, &order, reference));
    Ok(Vertices {
        vertices,
        lods: layout.lods,
        counts: layout.counts,
        tangents,
    })
}

fn vertex_counts(
    reader: &Reader<'_>,
    checksum: i32,
    limit: usize,
) -> io::Result<(usize, [usize; super::MAX_LODS])> {
    if reader.bytes(0, 4)? != b"IDSV" || reader.int(4)? != 4 {
        return Err(invalid("Expected an IDSV version 4 vertex file"));
    }
    let actual = reader.int(8)?;
    if actual != checksum {
        return Err(invalid(&format!(
            "VVD checksum {actual:08x} does not match MDL checksum {checksum:08x}"
        )));
    }
    let lods = reader.count(12, super::MAX_LODS)?;
    if lods == 0 {
        return Err(invalid("VVD requires at least one LOD"));
    }
    let count = reader.count(16, limit)?;
    if count == 0 {
        return Err(invalid("VVD has no vertices"));
    }
    let mut previous = count;
    let mut counts = [0; super::MAX_LODS];
    for (lod, count) in counts[..lods].iter_mut().enumerate() {
        let value = reader.count(16 + lod * 4, limit)?;
        if value > previous {
            return Err(invalid("VVD LOD vertex counts must decrease"));
        }
        previous = value;
        *count = value;
    }
    Ok((lods, counts))
}

fn fixed_vertex_order(
    reader: &Reader<'_>,
    layout: &Layout,
    check_lods: bool,
    budget: &mut Budget<'_>,
) -> io::Result<Vec<usize>> {
    let fixups = &layout.fixups;
    let count = layout.counts[0];
    let mut order = Vec::with_capacity(count);
    let mut fixed_counts = [0usize; super::MAX_LODS];
    if fixups.len == 0 {
        order.extend(0..count);
    } else {
        for index in 0..fixups.len {
            budget.checkpoint(index)?;
            let fixup = fixups.at(index)?;
            let lod = reader.count(fixup, super::MAX_LODS - 1)?;
            if lod >= layout.lods {
                return Err(invalid("VVD fixup references an unavailable LOD"));
            }
            let source = reader.count(fixup + 4, count)?;
            let size = reader.count(fixup + 8, count)?;
            let end = source
                .checked_add(size)
                .filter(|&end| end <= count)
                .ok_or_else(|| invalid("VVD fixup exceeds the vertex stream"))?;
            if order.len() + size > count {
                return Err(invalid("VVD fixups exceed the root vertex count"));
            }
            if check_lods {
                for value in &mut fixed_counts[..=lod] {
                    *value = value
                        .checked_add(size)
                        .ok_or_else(|| invalid("VVD fixed-up LOD vertex count overflow"))?;
                }
            }
            order.extend(source..end);
        }
        if order.len() != count {
            return Err(invalid("VVD fixups do not cover the root vertex count"));
        }
        if check_lods && fixed_counts[..layout.lods] != layout.counts[..layout.lods] {
            return Err(invalid(
                "VVD fixups do not match declared LOD vertex counts",
            ));
        }
    }
    Ok(order)
}

pub(super) fn animation_mesh(
    data: &[u8],
    checksum: i32,
    limit: usize,
    reference_skinning: Vec<DAffine3>,
) -> io::Result<AnimationMesh> {
    let reader = Reader::new(data, HEADER_BYTES)?;
    let layout = layout(&reader, checksum, limit)?;
    let count = layout.counts[0];
    let order = fixed_vertex_order(&reader, &layout, true, &mut Budget::ordinary())?;
    let mut seen = vec![false; count];
    let mut vertices = Vec::with_capacity(count);
    for &index in &order {
        if std::mem::replace(&mut seen[index], true) {
            return Err(invalid("Animated VVD fixups repeat a root vertex"));
        }
        let offset = layout.start + index * VERTEX_BYTES;
        let Vertex {
            position, normal, ..
        } = bind_vertex(&reader, offset)?;
        vertices.push(AnimationVertex {
            position,
            normal,
            weights: VertexWeights::read(&reader, offset, reference_skinning.len())?
                .for_animation()?,
        });
    }
    let tangents = read_tangents(&reader, &layout, &order, None).map_err(|error| error.to_string());
    Ok(AnimationMesh {
        vertices: vertices.into_boxed_slice(),
        tangents,
        reference_skinning: reference_skinning.into_boxed_slice(),
    })
}

fn bind_vertex(reader: &Reader<'_>, offset: usize) -> io::Result<Vertex> {
    let position = reader.vector(offset + 16)?;
    if position
        .iter()
        .any(|value| f64::from(value.abs()) > MAX_SKIN_COORDINATE)
    {
        return Err(invalid("model vertices must fit ±65536 units"));
    }
    Ok(Vertex {
        position,
        normal: reader.vector(offset + 28)?,
        uv: [reader.float(offset + 40)?, reader.float(offset + 44)?],
    })
}

fn tangent_start(reader: &Reader<'_>, layout: &Layout) -> io::Result<usize> {
    let count = layout.counts[0];
    let fixups = &layout.fixups;
    let start = usize::try_from(reader.int(60)?)
        .map_err(|_| invalid("VVD tangent stream has a negative offset"))?;
    if start == 0 {
        return Err(invalid("VVD has no tangent stream"));
    }
    if start < layout.start + count * VERTEX_BYTES {
        return Err(invalid("VVD needs a complete separate tangent stream"));
    }
    reader.bytes(start, count * TANGENT_BYTES)?;
    if fixups.len != 0
        && start < fixups.start + fixups.len * FIXUP_BYTES
        && fixups.start < start + count * TANGENT_BYTES
    {
        return Err(invalid("VVD tangent stream overlaps the fixup table"));
    }
    Ok(start)
}

fn tangent(reader: &Reader<'_>, start: usize, index: usize) -> io::Result<[f32; 4]> {
    let offset = start + index * TANGENT_BYTES;
    let xyz = reader.vector(offset)?;
    let sign = reader.float(offset + 12)?;
    if !matches!(sign, -1.0 | 1.0) {
        return Err(invalid("VVD tangent handedness must be -1 or 1"));
    }
    Ok([xyz[0], xyz[1], xyz[2], sign])
}

fn read_tangents(
    reader: &Reader<'_>,
    layout: &Layout,
    order: &[usize],
    reference: Option<&[DAffine3]>,
) -> io::Result<Box<[[f32; 4]]>> {
    let start = tangent_start(reader, layout)?;
    let mut tangents = Vec::new();
    tangents
        .try_reserve_exact(order.len())
        .map_err(|_| invalid("VVD tangent preview allocation failed"))?;
    for &index in order {
        let tangent = tangent(reader, start, index)?;
        tangents.push(match reference {
            Some(transforms) => {
                let offset = layout.start + index * VERTEX_BYTES;
                VertexWeights::read(reader, offset, transforms.len())?
                    .tangent(transforms, tangent)?
            }
            None => tangent,
        });
    }
    Ok(tangents.into_boxed_slice())
}

pub(super) fn validate_tangents(
    data: &[u8],
    checksum: i32,
    budget: &mut Budget<'_>,
) -> io::Result<()> {
    let reader = Reader::new(data, HEADER_BYTES)?;
    let layout = layout(&reader, checksum, MAX_VERTICES)?;
    let count = layout.counts[0];
    let start = tangent_start(&reader, &layout)?;
    budget.charge(0, count * 5)?;
    for index in 0..count {
        budget.checkpoint(index)?;
        let [x, y, z, _] = tangent(&reader, start, index)?;
        if (x * x + y * y + z * z - 1.0).abs() > 0.01 {
            return Err(invalid("Portable VVD tangents must have unit length"));
        }
    }
    Ok(())
}
