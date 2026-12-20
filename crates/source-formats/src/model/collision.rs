use std::io;

use glam::Vec3;

use super::{bones, invalid, reader::Reader};
use crate::mdl;

const HEADER_BYTES: usize = 48;
const NODE_BYTES: usize = 28;
const UNIT_BYTES: usize = 16;
const INCHES_PER_METRE: f32 = 39.37008;

pub struct CollisionContents(Vec<i32>);

#[derive(Debug)]
pub struct ConvexHull {
    pub contents: i32,
    pub triangles: Vec<[Vec3; 3]>,
}

impl CollisionContents {
    pub fn read(mdl: &[u8]) -> io::Result<Self> {
        let reader = Reader::new(mdl, 336)?;
        let bones = reader.bones(bones::MAX_BONES)?;
        let mut contents = Vec::with_capacity(bones.len + 1);
        contents.push(reader.int(332)?);
        for index in 0..bones.len {
            contents.push(reader.int(bones.at(index)? + 180)?);
        }
        Ok(Self(contents))
    }

    pub fn trace_hulls(&self, phy: &[u8], checksum: i32) -> io::Result<(usize, Vec<ConvexHull>)> {
        let (solids, body) = mdl::physics_collision(phy, checksum)?;
        Ok((solids, self.solid_hulls(body, |_, _| Ok(()))?))
    }

    pub(super) fn solid_hulls(
        &self,
        body: &[u8],
        mut admit_ledge: impl FnMut(usize, usize) -> io::Result<()>,
    ) -> io::Result<Vec<ConvexHull>> {
        let header = Reader::new(body, HEADER_BYTES)?;
        let size = (header.int(28)? >> 8) as usize;
        let reader = Reader::new(header.bytes(0, size)?, HEADER_BYTES)?;
        let root = reader.count(32, size)?;
        if root < HEADER_BYTES {
            return Err(invalid("physics collision tree overlaps its header"));
        }
        let mut pending = vec![root];
        let mut visited = vec![false; (size - root) / NODE_BYTES];
        let mut remaining = size / UNIT_BYTES;
        let mut hulls = Vec::new();
        while let Some(node) = pending.pop() {
            let slot = node
                .checked_sub(root)
                .filter(|offset| offset.is_multiple_of(NODE_BYTES))
                .and_then(|offset| visited.get_mut(offset / NODE_BYTES))
                .ok_or_else(|| invalid("physics collision tree node is out of range"))?;
            if std::mem::replace(slot, true) {
                return Err(invalid("physics collision tree repeats a node"));
            }
            let right = reader.relative(node, 0)?;
            if right != node {
                pending.push(right);
                pending.push(node + NODE_BYTES);
                continue;
            }
            let ledge = reader.relative(node, 4)?;
            reader.bytes(ledge, UNIT_BYTES)?;
            let base = reader.relative(ledge, 0)?;
            let count = reader.short(ledge + 12)? as usize;
            if ledge < HEADER_BYTES
                || base < HEADER_BYTES
                || !(1..=i16::MAX as usize).contains(&count)
                || count > remaining
            {
                return Err(invalid("invalid physics convex offsets or triangle count"));
            }
            remaining -= count;
            let bone_slot = reader.int(ledge + 4)? as usize;
            let contents = *self
                .0
                .get(bone_slot)
                .ok_or_else(|| invalid("physics convex references an unknown model bone"))?;
            admit_ledge(bone_slot, count)?;
            reader.bytes(ledge + UNIT_BYTES, count * UNIT_BYTES)?;
            let mut triangles = Vec::with_capacity(count);
            for index in 1..=count {
                let record = ledge + index * UNIT_BYTES;
                let point = |edge| {
                    let id = reader.short(record + edge)? as usize;
                    reader.bytes(base + id * UNIT_BYTES, UNIT_BYTES)?;
                    let [x, y, z] = reader.vector(base + id * UNIT_BYTES)?;
                    let vertex = Vec3::new(x, z, -y) * INCHES_PER_METRE;
                    if !vertex.is_finite() {
                        return Err(invalid(
                            "physics convex vertex exceeds the coordinate range",
                        ));
                    }
                    Ok(vertex)
                };
                let triangle = [point(12)?, point(8)?, point(4)?];
                let [a, b, c] = triangle.map(|v| v.as_dvec3());
                if (b - a).cross(c - a).length_squared() == 0.0 {
                    return Err(invalid("physics convex has a collapsed triangle"));
                }
                triangles.push(triangle);
            }
            hulls.push(ConvexHull {
                contents,
                triangles,
            });
        }
        Ok(hulls)
    }
}
