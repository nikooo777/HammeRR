use glam::DVec3;
use map_core::Plane;

use super::{Admission, Limits, RootSide, Stats, Surface, checked_total};
use crate::winding::{ON_EPSILON, Side};

const BASIS: [DVec3; 3] = [DVec3::X, DVec3::Y, DVec3::Z];
const ROUND_OFF: f64 = 32.0 * f64::EPSILON * crate::map::MAX_COMPILE_COORD;

pub(super) enum Attributes {
    Terrain {
        source: RootSide,
        texture_vectors: [[f32; 4]; 2],
        base: [DVec3; 3],
        alpha: DVec3,
    },
    Model {
        entity: u32,
        uvs: [[f32; 2]; 3],
    },
}

pub(super) struct Triangle<'a> {
    pub points: [DVec3; 3],
    pub normals: [DVec3; 3],
    pub material: &'a str,
    pub attributes: Attributes,
}

#[derive(Clone, Copy)]
enum Contact {
    None,
    Compare(usize),
    Expect(bool),
}

struct Fragment {
    node: usize,
    weights: Vec<DVec3>,
    contact: Contact,
}

pub(super) struct Output<'a> {
    pub surfaces: &'a mut Vec<Surface>,
    pub stats: &'a mut Stats,
    limits: Limits,
    pending: Vec<Fragment>,
}

fn pending_limit(limits: Limits) -> usize {
    limits
        .faces
        .pending
        .min(limits.tree.pending)
        .min(limits.tree.nodes)
}

pub(super) fn scratch(limits: Limits) -> [(usize, usize); 2] {
    [
        (pending_limit(limits), size_of::<Fragment>()),
        (limits.faces.points, size_of::<DVec3>()),
    ]
}

impl<'a> Output<'a> {
    pub fn new(surfaces: &'a mut Vec<Surface>, stats: &'a mut Stats, limits: Limits) -> Self {
        Self {
            surfaces,
            stats,
            limits,
            pending: Vec::new(),
        }
    }

    pub fn append(
        &mut self,
        source: Triangle<'_>,
        whole: bool,
        admission: &mut Admission<'_>,
    ) -> Result<(), String> {
        let normal = checked_normal(source.points)?;
        if whole {
            return self.emit(&source, normal, BASIS, None, admission);
        }
        let capacity = pending_limit(self.limits);
        if capacity == 0 {
            return Err("Sky mesh exceeded its pending fragment budget".into());
        }
        self.pending
            .try_reserve_exact(capacity)
            .map_err(|error| format!("Sky mesh fragment allocation failed: {error}"))?;
        let mut slots = checked_total(0, 3, self.limits.faces.points, "mesh clipping point")?;
        let mut weights = BASIS.to_vec();
        let tree = admission.tree;
        for side in &tree.nodes[0].volume.sides {
            let plane = source.project(admission.planes.get(side.plane));
            match classify(plane, &weights, admission)? {
                Side::Back => {}
                Side::Front | Side::On => return Ok(()),
                Side::Cross => {
                    charge_split(&weights, &mut slots, self.limits, admission)?;
                    weights = clipped(plane, &weights)?;
                }
            }
        }
        self.pending.push(Fragment {
            node: 0,
            weights,
            contact: Contact::None,
        });
        while let Some(mut fragment) = self.pending.pop() {
            admission.consume(1)?;
            let node = &tree.nodes[fragment.node];
            if let Some((index, [front, back])) = node.split {
                let plane = source.project(admission.planes.get(index));
                match classify(plane, &fragment.weights, admission)? {
                    Side::Front => fragment.node = front,
                    Side::Back => fragment.node = back,
                    Side::Cross => {
                        checked_total(self.pending.len(), 2, capacity, "pending mesh fragment")?;
                        charge_split(&fragment.weights, &mut slots, self.limits, admission)?;
                        let reverse = Plane {
                            normal: -plane.normal,
                            dist: 0.0,
                        };
                        self.pending.push(Fragment {
                            node: front,
                            weights: clipped(reverse, &fragment.weights)?,
                            contact: fragment.contact,
                        });
                        fragment.weights = clipped(plane, &fragment.weights)?;
                        fragment.node = back;
                    }
                    Side::On => {
                        if !matches!(fragment.contact, Contact::None) {
                            return Err("Sky mesh has ambiguous overlapping split planes".into());
                        }
                        // Repartition each front-leaf fragment through the back subtree and require matching membership.
                        fragment.contact = Contact::Compare(back);
                        fragment.node = front;
                    }
                }
                self.pending.push(fragment);
                continue;
            }
            let selected = !node.solid() && admission.selected_leaves.contains(&fragment.node);
            match fragment.contact {
                Contact::Compare(other) => {
                    fragment.node = other;
                    fragment.contact = Contact::Expect(selected);
                    self.pending.push(fragment);
                    continue;
                }
                Contact::Expect(expected) if selected != expected => {
                    return Err("Sky mesh lies along a selected component boundary; move it clear of the wall".into());
                }
                _ => {}
            }
            if selected {
                let weights = &fragment.weights;
                for pair in weights[1..].windows(2) {
                    self.emit(
                        &source,
                        normal,
                        [weights[0], pair[0], pair[1]],
                        Some(fragment.node),
                        admission,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn emit(
        &mut self,
        source: &Triangle<'_>,
        source_normal: DVec3,
        weights: [DVec3; 3],
        leaf: Option<usize>,
        admission: &mut Admission<'_>,
    ) -> Result<(), String> {
        admission.consume(36 + source.material.len().div_ceil(64))?;
        let len = self.surfaces.len();
        checked_total(len, 1, self.limits.faces.faces, "mesh output surface")?;
        self.stats.vertices = checked_total(
            self.stats.vertices,
            3,
            self.limits.vertices,
            "output vertex",
        )?;
        if len == self.surfaces.capacity() {
            let extra = len.max(64).min(self.limits.faces.faces - len);
            self.surfaces
                .try_reserve_exact(extra)
                .map_err(|error| format!("Sky mesh output allocation failed: {error}"))?;
        }
        let interpolate = |[a, b, c]: [DVec3; 3]| weights.map(|w| a * w.x + b * w.y + c * w.z);
        let points = interpolate(source.points);
        let normal = checked_normal(points)?;
        if normal.dot(source_normal) <= 0.0 {
            return Err("Sky mesh clipping reversed its source winding".into());
        }
        if let Some(leaf) = leaf {
            check_display_leaf(points, leaf, admission)?;
        }
        let normals = interpolate(source.normals);
        if normals.iter().any(|value| {
            let length = value.as_vec3().length_squared();
            !length.is_finite() || length <= 0.0
        }) {
            return Err("Sky mesh has an invalid interpolated display normal".into());
        }
        let mut surface = Surface {
            vertices: points.to_vec(),
            normal,
            material: source.material.to_owned(),
            texture_vectors: [[0.0; 4]; 2],
            texture_points: None,
            normals: Some(normals.to_vec()),
            normalized_uvs: None,
            blend_alpha: None,
            source_model: None,
            flags: 0,
            source_sides: Vec::new(),
        };
        match source.attributes {
            Attributes::Terrain {
                source,
                texture_vectors,
                base,
                alpha,
            } => {
                surface.source_sides = vec![source];
                surface.texture_vectors = texture_vectors;
                surface.texture_points = Some(interpolate(base).to_vec());
                surface.blend_alpha = Some(weights.map(|w| w.dot(alpha) as f32).to_vec());
            }
            Attributes::Model { entity, uvs } => {
                let uv = uvs.map(|[u, v]| DVec3::new(f64::from(u), f64::from(v), 0.0));
                surface.normalized_uvs = Some(
                    interpolate(uv)
                        .map(|uv| uv.truncate().as_vec2().to_array())
                        .to_vec(),
                );
                surface.source_model = Some(entity);
            }
        }
        self.surfaces.push(surface);
        Ok(())
    }
}

impl Triangle<'_> {
    // In barycentric space each axis carries its original vertex's signed distance.
    fn project(&self, plane: &crate::planes::Plane) -> Plane {
        Plane {
            normal: DVec3::from_array(self.points.map(|point| {
                let d = plane.distance(point);
                if d.abs() <= ROUND_OFF { 0.0 } else { d }
            })),
            dist: 0.0,
        }
    }
}

fn check_display_leaf(
    points: [DVec3; 3],
    leaf: usize,
    admission: &mut Admission<'_>,
) -> Result<(), String> {
    let packed = points.map(|point| point.as_vec3().as_dvec3());
    let tree = admission.tree;
    let mut boundary = false;
    for side in &tree.nodes[leaf].volume.sides {
        admission.consume(3)?;
        let plane = admission.planes.get(side.plane);
        let distances = DVec3::from_array(packed.map(|point| plane.distance(point)));
        if distances.max_element() > ON_EPSILON {
            return Err("Sky mesh crosses its clipped leaf in display precision".into());
        }
        boundary |= distances.element_sum() >= -3.0 * ROUND_OFF;
    }
    if boundary {
        let center = (packed[0] + packed[1] + packed[2]) / 3.0;
        if !admission.contains((center, center))? {
            return Err(
                "Sky mesh reaches an ambiguous component boundary in display precision".into(),
            );
        }
    }
    Ok(())
}

fn classify(
    plane: Plane,
    weights: &[DVec3],
    admission: &mut Admission<'_>,
) -> Result<Side, String> {
    admission.consume(3 + weights.len())?;
    let mut front = false;
    let mut back = false;
    for &weight in weights {
        let d = plane.distance_to(weight);
        front |= d > ROUND_OFF;
        back |= d < -ROUND_OFF;
    }
    Ok(match (front, back) {
        (true, true) => Side::Cross,
        (true, false) => Side::Front,
        (false, true) => Side::Back,
        (false, false) => Side::On,
    })
}

fn charge_split(
    weights: &[DVec3],
    slots: &mut usize,
    limits: Limits,
    admission: &mut Admission<'_>,
) -> Result<(), String> {
    let cost = 8 * (weights.len() + 1);
    *slots = checked_total(*slots, cost, limits.faces.points, "mesh clipping point")?;
    admission.consume(cost)
}

fn clipped(plane: Plane, weights: &[DVec3]) -> Result<Vec<DVec3>, String> {
    let polygon = plane.clip_behind_exact(weights);
    if polygon.len() < 3
        || polygon.len() > weights.len() + 1
        || polygon.iter().any(|w| {
            !w.is_finite() || w.min_element() < 0.0 || (w.element_sum() - 1.0).abs() > 1e-12
        })
    {
        return Err("Sky mesh clipping lost a finite convex fragment".into());
    }
    Ok(polygon)
}

fn checked_normal(points: [DVec3; 3]) -> Result<DVec3, String> {
    let winding = |[a, b, c]: [DVec3; 3]| (c - a).cross(b - a);
    let normal = winding(points);
    let packed = winding(points.map(|point| point.as_vec3().as_dvec3()));
    if !normal.is_finite()
        || normal.length_squared() < 1e-12
        || !packed.is_finite()
        || packed.length_squared() < 1e-12
        || normal.dot(packed) <= 0.0
    {
        return Err("Sky mesh triangle collapses or reverses in display precision".into());
    }
    Ok(normal)
}
