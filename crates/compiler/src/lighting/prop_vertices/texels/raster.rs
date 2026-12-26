use glam::{DVec2, DVec3, I64Vec2};
use source_formats::model::Model;

use crate::exact::Rational;
use crate::lighting::bake::Budget;

// Bounding coordinates by 2^62 leaves room for signed products and differences.
const UNIT: i64 = 1 << 53;
const MAX_SIDE: u32 = ((1_i64 << 62) / UNIT) as u32;
const CELL_AREA: i128 = (UNIT as i128) * (UNIT as i128);
const CLIP_WORK: usize = 32_768;

struct Triangle {
    ordinal: usize,
    indices: [u32; 3],
    uv: [I64Vec2; 3],
    min: I64Vec2,
    max: I64Vec2,
    determinant: i128,
}

fn turn(a: I64Vec2, b: I64Vec2, c: I64Vec2) -> i128 {
    let ab = b - a;
    let ac = c - a;
    i128::from(ab.x) * i128::from(ac.y) - i128::from(ab.y) * i128::from(ac.x)
}

impl Triangle {
    fn new(
        model: &Model,
        ordinal: usize,
        mut indices: [u32; 3],
        scale: DVec2,
    ) -> Result<Self, String> {
        let mut uv = [I64Vec2::ZERO; 3];
        for (point, index) in uv.iter_mut().zip(indices) {
            let vertex = model
                .vertices
                .get(index as usize)
                .ok_or("Prop lightmap triangle has an invalid vertex index")?;
            let coord = DVec2::from_array(vertex.uv.map(f64::from));
            if !coord.is_finite() || coord.min_element() < 0.0 || coord.max_element() > 1.0 {
                return Err("Prop lightmaps require finite primary UVs within [0, 1]".into());
            }
            let scaled = coord * scale;
            *point = scaled.as_i64vec2();
            if point.as_dvec2() != scaled {
                return Err("Prop lightmap UV exceeds the exact texel coordinate precision".into());
            }
        }
        let determinant = turn(uv[0], uv[1], uv[2]);
        if determinant == 0 {
            return Err("Prop lightmap triangle has zero primary UV area".into());
        }
        if determinant < 0 {
            uv.swap(1, 2);
            indices.swap(1, 2);
        }
        Ok(Self {
            ordinal,
            indices,
            uv,
            min: uv[0].min(uv[1]).min(uv[2]),
            max: uv[0].max(uv[1]).max(uv[2]),
            determinant: determinant.abs(),
        })
    }

    fn separates(&self, other: &Self) -> bool {
        (0..3).any(|i| {
            other
                .uv
                .iter()
                .all(|&point| turn(self.uv[i], self.uv[(i + 1) % 3], point) <= 0)
        })
    }

    fn coverage(
        &self,
        corner: I64Vec2,
        budget: &mut Budget<'_>,
    ) -> Result<Option<(DVec3, f64)>, String> {
        let [a, b, c] = self.uv;
        let corners = [I64Vec2::ZERO, I64Vec2::X, I64Vec2::ONE, I64Vec2::Y].map(|step| {
            let p = corner + step * UNIT;
            [turn(b, c, p), turn(c, a, p), turn(a, b, p)]
        });
        if (0..3).any(|axis| corners.iter().all(|p| p[axis] <= 0)) {
            return Ok(None);
        }
        if corners.iter().flatten().all(|&v| v >= 0) {
            let center = std::array::from_fn(|i| (corners[0][i] + corners[2][i]) as f64);
            return Ok(Some((
                DVec3::from_array(center) / (2.0 * self.determinant as f64),
                1.0,
            )));
        }
        budget.consume(CLIP_WORK)?;
        clipped(corners, self.determinant).map(Some)
    }
}

type Barycentric = [Rational; 3];

// Clip the square against the triangle's three zero-weight lines in unnormalized
// barycentric coordinates. Each cut can add at most one vertex.
fn clipped(corners: [[i128; 3]; 4], determinant: i128) -> Result<(DVec3, f64), String> {
    let mut polygon = [[Rational::ZERO; 3]; 7];
    for (point, corner) in polygon.iter_mut().zip(corners) {
        for (value, numerator) in point.iter_mut().zip(corner) {
            *value = Rational::new(numerator, 1)?;
        }
    }
    let mut len = corners.len();
    let mut output = polygon;
    for axis in 0..3 {
        let mut count = 0;
        for i in 0..len {
            let a = &polygon[i];
            let b = &polygon[(i + 1) % len];
            let side = a[axis].sign();
            if !side.is_lt() {
                output[count] = *a;
                count += 1;
            }
            if !side.is_eq() && side.reverse() == b[axis].sign() {
                let fraction = a[axis].div(a[axis].sub(b[axis])?)?;
                for j in 0..3 {
                    output[count][j] = a[j].add(fraction.mul(b[j].sub(a[j])?)?)?;
                }
                count += 1;
            }
        }
        std::mem::swap(&mut polygon, &mut output);
        len = count;
        if len < 3 {
            return Err("Prop lightmap clipping lost a positive triangle intersection".into());
        }
    }
    let anchor = &polygon[0];
    let mut area = Rational::ZERO;
    let mut moment: Barycentric = [Rational::ZERO; 3];
    for pair in polygon[1..len].windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let cross = a[0]
            .sub(anchor[0])?
            .mul(b[1].sub(anchor[1])?)?
            .sub(a[1].sub(anchor[1])?.mul(b[0].sub(anchor[0])?)?)?;
        area = area.add(cross)?;
        for j in 0..3 {
            moment[j] = moment[j].add(cross.mul(anchor[j].add(a[j])?.add(b[j])?)?)?;
        }
    }
    if !area.sign().is_gt() {
        return Err("Prop lightmap clipping lost a positive triangle intersection".into());
    }
    let divisor = area.mul(Rational::new(3 * determinant, 1)?)?;
    let mut weights = DVec3::ZERO;
    for j in 0..3 {
        weights[j] = moment[j].div(divisor)?.approximate();
    }
    let coverage = area
        .div(Rational::new(2 * determinant, 1)?)?
        .div(Rational::new(CELL_AREA, 1)?)?
        .approximate();
    Ok((weights, coverage))
}

pub(super) fn visit(
    model: &Model,
    size: [u32; 2],
    budget: &mut Budget<'_>,
    mut sample: impl FnMut(usize, usize, DVec3, DVec3, f64, &mut Budget<'_>) -> Result<(), String>,
) -> Result<(), String> {
    if size.iter().any(|side| !(1..=MAX_SIDE).contains(side)) {
        return Err("Prop lightmap dimensions exceed the rasterizer's coordinate bounds".into());
    }
    let scale = DVec2::from_array(size.map(f64::from)) * UNIT as f64;
    let mut count = 0usize;
    for part in model.parts_for_body(0) {
        budget.consume(1)?;
        if !part.indices.len().is_multiple_of(3) {
            return Err("Prop lightmap mesh has incomplete triangle indices".into());
        }
        count = count
            .checked_add(part.indices.len() / 3)
            .ok_or("Prop lightmap triangle count overflow")?;
    }
    if count == 0 {
        return Err("Prop lightmap mesh has no triangles".into());
    }
    let _storage = budget.reserve::<Triangle>(count)?;
    let mut triangles = Vec::new();
    triangles
        .try_reserve_exact(count)
        .map_err(|_| "Cannot allocate prop lightmap triangles")?;
    for part in model.parts_for_body(0) {
        for &indices in part.indices.as_chunks::<3>().0 {
            budget.consume(128)?;
            triangles.push(Triangle::new(model, triangles.len(), indices, scale)?);
        }
    }
    budget.consume(count * (1 + count.ilog2() as usize))?;
    triangles.sort_unstable_by_key(|t| (t.min.x, t.indices));
    for (i, triangle) in triangles.iter().enumerate() {
        for other in &triangles[i + 1..] {
            budget.consume(32)?;
            if other.min.x >= triangle.max.x {
                break;
            }
            if other.min.y < triangle.max.y && triangle.min.y < other.max.y {
                budget.consume(256)?;
                if !triangle.separates(other) && !other.separates(triangle) {
                    return Err("Prop lightmap primary UV triangles overlap; unwrap the model into a single non-overlapping atlas".into());
                }
            }
        }
    }
    for triangle in triangles {
        budget.consume(128)?;
        let vertices = triangle.indices.map(|i| model.vertices[i as usize]);
        let points = vertices.map(|v| DVec3::from_array(v.position.map(f64::from)));
        let [a, b, c] = points;
        if (b - a).cross(c - a).try_normalize().is_none() {
            return Err("Prop lightmap triangle has invalid or degenerate positions".into());
        }
        let mut normals = [DVec3::ZERO; 3];
        for (normal, vertex) in normals.iter_mut().zip(vertices) {
            *normal = DVec3::from_array(vertex.normal.map(f64::from))
                .try_normalize()
                .ok_or("Prop lightmap vertex normal is invalid")?;
        }
        let first = triangle.min / UNIT;
        let last = (triangle.max - I64Vec2::ONE) / UNIT;
        for y in first.y..=last.y {
            budget.consume(128 * (last.x - first.x + 1) as usize)?;
            for x in first.x..=last.x {
                let (weights, coverage) = if first == last {
                    (
                        DVec3::splat(1.0 / 3.0),
                        triangle.determinant as f64 / (2.0 * CELL_AREA as f64),
                    )
                } else if let Some(cell) = triangle.coverage(I64Vec2::new(x, y) * UNIT, budget)? {
                    cell
                } else {
                    continue;
                };
                let interpolate =
                    |[a, b, c]: [DVec3; 3]| a * weights.x + b * weights.y + c * weights.z;
                let point = interpolate(points);
                let normal = interpolate(normals)
                    .try_normalize()
                    .ok_or("Prop lightmap normal vanishes inside a triangle")?;
                let index = y as usize * size[0] as usize + x as usize;
                sample(index, triangle.ordinal, point, normal, coverage, budget)?;
            }
        }
    }
    Ok(())
}
