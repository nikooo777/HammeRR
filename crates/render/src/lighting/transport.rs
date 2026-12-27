use glam::{Vec2, Vec3};
use source_formats::vtf::Vtf;

use super::{MAX_INDIRECT_SAMPLES, MAX_SHADOW_TRIANGLES, Quality};
use crate::materials::MaterialInfo;
use crate::scene::{SHADOW_CASTER, Vertex};
use crate::{MaterialLibrary, SceneMesh};

const LEAF_SIZE: usize = 4;
const GRID_SPACING: f32 = 32.0;

#[derive(Debug, Default)]
pub(crate) struct Transport {
    pub nodes: Vec<[f32; 4]>,
    pub samples: Vec<[[f32; 4]; 2]>,
}

impl SceneMesh {
    pub fn prepare_lighting(&mut self, library: &MaterialLibrary, quality: Quality) {
        self.lighting.report.quality = quality;
        self.lighting.report.sky_missing = false;
        self.transport = None;
        if quality == Quality::Fast
            || !self.lighting.report.active
            || self.lighting.lights.is_empty()
        {
            return;
        }
        match Transport::prepare(self, library) {
            Ok(transport) => self.transport = Some(transport),
            Err(error) => {
                let report = &mut self.lighting.report;
                report.active = false;
                report.unavailable = Some(format!(
                    "Detail lighting: {error}. Choose Fast to preview without shadows"
                ));
                report.excluded_receivers += report.admitted_receivers;
                report.admitted_receivers = 0;
                report.terrain.exclude_admitted();
                report.models.exclude_admitted();
                for vertex in &mut self.vertices {
                    if vertex.lighting_receiver == 1 {
                        vertex.lighting_receiver = 0;
                    }
                }
            }
        }
    }
}

struct Triangle {
    points: [Vec3; 3],
    reflectivity: Vec3,
}

fn texture_reflectivity(texture: &Vtf) -> Result<Vec3, &'static str> {
    let value = Vec3::from_array(texture.reflectivity);
    if !value.is_finite() || value.min_element() < 0.0 || value.max_element() > 1.0 {
        return Err("VTF reflectivity must be finite and between 0 and 1");
    }
    Ok(value)
}

fn reflectivity(material: &MaterialInfo, corners: [&Vertex; 3]) -> Result<Vec3, String> {
    if material.sky {
        return Ok(Vec3::NEG_ONE);
    }
    if corners[0].lighting_receiver != 1 {
        return Ok(Vec3::ZERO);
    }
    if let Some(value) = &material.reflectivity {
        return value.clone().map(Vec3::from_array);
    }
    let base = texture_reflectivity(material.base.as_ref().ok_or("Missing base reflectivity")?)?;
    let Some(blend) = &material.blend else {
        return Ok(base);
    };
    let alpha = corners.iter().map(|v| f32::from(v.color[3])).sum::<f32>() / (3.0 * 255.0);
    Ok(base.lerp(texture_reflectivity(blend)?, alpha))
}

impl Transport {
    fn prepare(mesh: &mut SceneMesh, library: &MaterialLibrary) -> Result<Self, String> {
        let mut triangles = Vec::new();
        let mut sky = false;
        for batch in &mesh.batches {
            let material = library.get(batch.material);
            if !material.casts_shadow && !material.sky {
                continue;
            }
            let start = batch.first_index as usize;
            let indices = &mesh.indices[start..start + batch.index_count as usize];
            for ids in indices.as_chunks::<3>().0 {
                let corners = ids.map(|id| &mesh.vertices[id as usize]);
                if corners[0].texture_flags & SHADOW_CASTER == 0 {
                    continue;
                }
                if triangles.len() == MAX_SHADOW_TRIANGLES {
                    return Err(format!("more than {MAX_SHADOW_TRIANGLES} shadow triangles"));
                }
                let mut points = corners.map(|vertex| Vec3::from_array(vertex.position));
                if points.iter().any(|p| {
                    !p.is_finite()
                        || p.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT as f32
                }) {
                    return Err(format!(
                        "{} has a shadow caster outside Source coordinates",
                        material.name
                    ));
                }
                let geometric = (points[1] - points[0]).cross(points[2] - points[0]);
                if geometric == Vec3::ZERO {
                    continue;
                }
                if geometric.dot(Vec3::from_array(corners[0].normal)) < 0.0 {
                    points.swap(1, 2);
                }
                let reflectivity = reflectivity(material, corners)
                    .map_err(|error| format!("{}: {error}", material.name))?;
                sky |= material.sky;
                triangles.push(Triangle {
                    points,
                    reflectivity,
                });
            }
        }
        mesh.lighting.report.sky_missing = mesh.lighting.report.admitted_suns != 0 && !sky;
        let mut transport = Self::default();
        transport
            .nodes
            .try_reserve_exact(triangles.len() * 5 + 2)
            .map_err(|_| "cannot allocate the shadow hierarchy")?;
        if triangles.is_empty() {
            transport.nodes.push([0.0; 4]);
        } else {
            transport.build(&mut triangles);
        }
        for vertex in &mut mesh.vertices {
            if vertex.lighting_receiver == 1 {
                vertex.baked_irradiance = [0.0; 3];
            }
        }
        for range in &mesh.flat_receivers {
            transport.grid(&mut mesh.vertices[range.clone()])?;
        }
        for vertex in &mut mesh.vertices {
            if vertex.lighting_receiver == 1 && vertex.baked_irradiance[2] == 0.0 {
                transport.reserve(1)?;
                vertex.baked_irradiance = [transport.samples.len() as f32, 0.0, -1.0];
                transport.samples.push([
                    Vec3::from_array(vertex.position).extend(0.0).to_array(),
                    Vec3::from_array(vertex.normal)
                        .normalize()
                        .extend(0.0)
                        .to_array(),
                ]);
            }
        }
        Ok(transport)
    }

    // Preorder with an escape offset per node. Leaves inline three vec4s per triangle.
    fn build(&mut self, triangles: &mut [Triangle]) {
        let node = self.nodes.len();
        let mut low = Vec3::MAX;
        let mut high = Vec3::MIN;
        for &point in triangles.iter().flat_map(|t| &t.points) {
            low = low.min(point);
            high = high.max(point);
        }
        self.nodes.push(low.extend(0.0).to_array());
        self.nodes.push(high.extend(0.0).to_array());
        if triangles.len() <= LEAF_SIZE {
            self.nodes[node + 1][3] = triangles.len() as f32;
            for triangle in triangles {
                let [a, b, c] = triangle.points;
                let rgb = triangle.reflectivity;
                self.nodes.extend([
                    a.extend(rgb.x).to_array(),
                    (b - a).extend(rgb.y).to_array(),
                    (c - a).extend(rgb.z).to_array(),
                ]);
            }
        } else {
            let axis = (high - low).max_position();
            let mid = triangles.len() / 2;
            let center = |t: &Triangle| t.points[0][axis] + t.points[1][axis] + t.points[2][axis];
            triangles.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = triangles.split_at_mut(mid);
            self.build(left);
            self.build(right);
        }
        self.nodes[node][3] = self.nodes.len() as f32;
    }

    fn reserve(&mut self, count: usize) -> Result<(), String> {
        if self.samples.len() + count > MAX_INDIRECT_SAMPLES {
            return Err(format!(
                "more than {MAX_INDIRECT_SAMPLES} sky and bounce samples"
            ));
        }
        self.samples
            .try_reserve(count)
            .map_err(|_| "cannot allocate sky and bounce samples".into())
    }

    fn grid(&mut self, vertices: &mut [Vertex]) -> Result<(), String> {
        let origin = Vec3::from_array(vertices[0].position);
        let normal = Vec3::from_array(vertices[0].normal).normalize();
        let u = normal.any_orthonormal_vector();
        let v = normal.cross(u);
        let polygon = vertices
            .iter()
            .map(|vertex| {
                let relative = Vec3::from_array(vertex.position) - origin;
                Vec2::new(relative.dot(u), relative.dot(v))
            })
            .collect::<Vec<_>>();
        let low = polygon.iter().copied().reduce(Vec2::min).unwrap();
        let high = polygon.iter().copied().reduce(Vec2::max).unwrap();
        let cells = ((high - low) / GRID_SPACING).ceil().max(Vec2::ONE);
        let size = (cells + Vec2::ONE).as_uvec2();
        self.reserve((size.x * size.y) as usize)?;
        let start = (self.samples.len() + 1) as f32;
        let step = ((high - low) / cells).max(Vec2::splat(0.001));
        let center = polygon.iter().sum::<Vec2>() / polygon.len() as f32;
        for y in 0..size.y {
            for x in 0..size.x {
                let point = low + Vec2::new(x as f32, y as f32) * step;
                let point = on_face(point, &polygon, center);
                let position = origin + point.x * u + point.y * v;
                self.samples.push([
                    position.extend(size.x as f32).to_array(),
                    normal.extend(size.y as f32).to_array(),
                ]);
            }
        }
        for (vertex, point) in vertices.iter_mut().zip(polygon) {
            vertex.baked_irradiance = ((point - low) / step).extend(start).to_array();
        }
        Ok(())
    }
}

fn on_face(point: Vec2, polygon: &[Vec2], center: Vec2) -> Vec2 {
    let mut outside = false;
    let mut best = center;
    for (&a, &b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let edge = b - a;
        if edge == Vec2::ZERO {
            continue;
        }
        outside |= edge.perp_dot(point - a) * edge.perp_dot(center - a) < 0.0;
        let nearest = a + edge * ((point - a).dot(edge) / edge.length_squared()).clamp(0.0, 1.0);
        if point.distance_squared(nearest) < point.distance_squared(best) {
            best = nearest;
        }
    }
    let inside = if outside { best } else { point };
    inside + (center - inside).clamp_length_max(0.125)
}
