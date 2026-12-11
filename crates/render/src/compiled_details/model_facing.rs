use std::ops::Range;

use glam::{Mat3, Vec2, Vec3};
use source_formats::bsp::DetailProp;

use super::{MAX_BYTES, Part};
use crate::{
    SceneMesh,
    scene::{LineVertex, Vertex},
};

const FULL_FACING_MODEL: u32 = 1 << 10;
const VERTICAL_FACING_MODEL: u32 = 1 << 11;
const FACING_MODEL_MASK: u32 = FULL_FACING_MODEL | VERTICAL_FACING_MODEL;
const MODEL_LIGHTMAP: [f32; 3] = [0.0, 0.0, -1.0];

pub(super) fn right_up(mut direction: Vec3, vertical: bool) -> [Vec3; 2] {
    if vertical {
        direction.z = 0.0;
    }
    let horizontal = direction.x.abs().max(direction.y.abs());
    if horizontal == 0.0 {
        return [
            Vec3::NEG_Y,
            if direction.z > 0.0 {
                Vec3::NEG_X
            } else {
                Vec3::X
            },
        ];
    }
    let yaw = Vec2::new(direction.x, direction.y) / horizontal;
    let yaw_length = yaw.length();
    let yaw = yaw / yaw_length;
    let pitch = Vec2::new(horizontal, direction.z) / horizontal.max(direction.z.abs());
    let pitch = Vec2::new(pitch.x * yaw_length, pitch.y).normalize();
    [
        Vec3::new(yaw.y, -yaw.x, 0.0),
        Vec3::new(-yaw.x * pitch.y, -yaw.y * pitch.y, pitch.x),
    ]
}

pub(crate) fn draw_sort_position(vertex: &Vertex) -> Vec3 {
    if vertex.texture_flags & FACING_MODEL_MASK != 0 {
        Vec3::from_array(vertex.lightmap)
    } else {
        Vec3::from_array(vertex.position)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ModelWireRange {
    origin: Vec3,
    vertical: bool,
    pub(super) lines: Range<usize>,
}

impl ModelWireRange {
    pub(super) fn from_part(mesh: &SceneMesh, part: &Part) -> Option<Self> {
        let vertex = mesh.vertices[part.vertices.clone()].first()?;
        let mode = vertex.texture_flags & FACING_MODEL_MASK;
        (mode != 0 && !part.wires.is_empty()).then(|| Self {
            origin: Vec3::from_array(vertex.lightmap),
            vertical: mode == VERTICAL_FACING_MODEL,
            lines: part.wires.clone(),
        })
    }
}

pub(crate) struct ModelWires {
    ranges: Vec<ModelWireRange>,
    local: Vec<LineVertex>,
    start: usize,
}

impl ModelWires {
    pub(crate) fn prepare(mesh: &SceneMesh) -> Result<Option<Self>, String> {
        let ranges = &mesh.detail_model_wire_ranges;
        let (Some(first), Some(last)) = (ranges.first(), ranges.last()) else {
            return Ok(None);
        };
        let start = first.lines.start;
        let local = mesh
            .wire_lines
            .get(start..last.lines.end)
            .ok_or("Compiled detail facing model wire range is invalid")?;
        let bytes = local.len().checked_mul(size_of::<LineVertex>());
        if bytes.is_none_or(|bytes| bytes > MAX_BYTES) {
            return Err("Compiled detail facing model wires exceed 32 MiB".into());
        }
        let mut expected = start;
        for range in ranges {
            if range.lines.start != expected
                || range.lines.is_empty()
                || !range.lines.len().is_multiple_of(2)
            {
                return Err("Compiled detail facing model wire ranges are inconsistent".into());
            }
            expected = range.lines.end;
        }
        let mut retained_lines = Vec::new();
        retained_lines
            .try_reserve_exact(local.len())
            .map_err(|_| "Compiled detail facing model wire allocation failed")?;
        retained_lines.extend_from_slice(local);
        let mut retained_ranges = Vec::new();
        retained_ranges
            .try_reserve_exact(ranges.len())
            .map_err(|_| "Compiled detail facing model wire range allocation failed")?;
        retained_ranges.extend_from_slice(ranges);
        Ok(Some(Self {
            ranges: retained_ranges,
            local: retained_lines,
            start,
        }))
    }

    pub(crate) fn byte_offset(&self) -> u64 {
        (self.start * size_of::<LineVertex>()) as u64
    }

    pub(crate) fn project(&self, eye: Vec3) -> Result<Vec<LineVertex>, String> {
        let mut projected = Vec::new();
        projected
            .try_reserve_exact(self.local.len())
            .map_err(|_| "Compiled detail facing model wire projection allocation failed")?;
        for range in &self.ranges {
            let [right, up] = right_up(eye - range.origin, range.vertical);
            let basis = Mat3::from_cols(up.cross(right), -right, up);
            projected.extend(
                self.local[range.lines.start - self.start..range.lines.end - self.start]
                    .iter()
                    .map(|line| LineVertex {
                        position: (range.origin + basis * Vec3::from_array(line.position))
                            .to_array(),
                        color: line.color,
                    }),
            );
        }
        Ok(projected)
    }
}

impl SceneMesh {
    pub fn set_compiled_detail_model_facing(
        &mut self,
        prop: &DetailProp,
        range: Range<usize>,
    ) -> Result<(), String> {
        let mode = match (prop.kind, prop.orientation) {
            (0, 1) => FULL_FACING_MODEL,
            (0, 2) => VERTICAL_FACING_MODEL,
            _ => return Err("Expected a camera-facing detail model".into()),
        };
        let vertices = self
            .vertices
            .get_mut(range)
            .ok_or("Compiled detail facing model vertex range is invalid")?;
        if !Vec3::from_array(prop.origin).is_finite()
            || vertices.iter().any(|vertex| {
                vertex.lightmap != MODEL_LIGHTMAP || vertex.texture_flags & FACING_MODEL_MASK != 0
            })
        {
            return Err(
                "Compiled detail facing model vertices have incompatible attributes".into(),
            );
        }
        for vertex in vertices {
            vertex.lightmap = prop.origin;
            vertex.texture_flags |= mode;
        }
        Ok(())
    }
}
