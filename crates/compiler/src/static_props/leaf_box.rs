use super::*;

const CLIP_EPSILON: f64 = 1e-8;
const MAX_CLIPPED_POINTS: usize = 4_000_000;
const MAX_FRAGMENT_POINTS: usize = 4096;
const MAX_FRAGMENT_FACES: usize = 256;
const BOX_FACES: [[usize; 4]; 6] = [
    [0, 1, 3, 2],
    [4, 6, 7, 5],
    [0, 2, 6, 4],
    [1, 5, 7, 3],
    [0, 4, 5, 1],
    [2, 3, 7, 6],
];

pub(super) struct Mesh {
    points: Box<[DVec3]>,
    center: DVec3,
    radius: DVec3,
    centroid: DVec3,
}

struct Budget<'a> {
    work: &'a mut usize,
    points: &'a mut usize,
    control: &'a Control,
}

impl Budget<'_> {
    fn consume(&mut self, amount: usize) -> Result<(), String> {
        self.control.checkpoint()?;
        *self.work = self
            .work
            .checked_add(amount)
            .filter(|&work| work <= MAX_LEAF_WORK)
            .ok_or("Static-prop leaf clipping exceeded its work budget")?;

        Ok(())
    }

    fn reserve(&mut self, points: usize, faces: usize) -> Result<(), String> {
        self.consume(points + faces)?;
        if points > MAX_FRAGMENT_POINTS || faces > MAX_FRAGMENT_FACES {
            return Err("Static-prop leaf clipping exceeded its convex-fragment budget".into());
        }
        self.charge_points(points)
    }

    fn charge_points(&mut self, points: usize) -> Result<(), String> {
        *self.points = self
            .points
            .checked_add(points)
            .filter(|&points| points <= MAX_CLIPPED_POINTS)
            .ok_or("Static-prop leaf clipping exceeded its point allocation budget")?;
        Ok(())
    }
}

fn push(points: &mut Vec<DVec3>, point: DVec3) -> Result<(), String> {
    if points.len() == points.capacity() {
        return Err("Static-prop convex clipping exceeded its reserved point count".into());
    }
    points.push(point);
    Ok(())
}

struct Hull {
    faces: Vec<Vec<DVec3>>,
}

impl Hull {
    fn from_mesh(mesh: &Mesh, budget: &mut Budget<'_>) -> Result<Self, String> {
        let points = std::array::from_fn::<_, 8, _>(|corner| {
            mesh.center
                + DVec3::from_array(std::array::from_fn(|axis| {
                    if corner & (1 << axis) == 0 {
                        -mesh.radius[axis]
                    } else {
                        mesh.radius[axis]
                    }
                }))
        });
        budget.reserve(BOX_FACES.len() * BOX_FACES[0].len(), BOX_FACES.len())?;
        Ok(Self {
            faces: BOX_FACES
                .iter()
                .map(|face| face.iter().map(|&index| points[index]).collect())
                .collect(),
        })
    }

    fn clip(
        &self,
        normal: DVec3,
        distance: f64,
        budget: &mut Budget<'_>,
    ) -> Result<Option<Self>, String> {
        let points = self.faces.iter().map(Vec::len).sum::<usize>();
        budget.consume(points)?;
        let epsilon = normal.length() * CLIP_EPSILON;
        let signed = |point: DVec3| {
            let value = normal.dot(point) - distance;
            if value.abs() <= epsilon { 0.0 } else { value }
        };
        let mut inside = false;
        let mut outside = false;
        for &point in self.faces.iter().flatten() {
            let value = signed(point);
            inside |= value >= 0.0;
            outside |= value < 0.0;
        }
        if !inside {
            return Ok(None);
        }
        if !outside {
            budget.reserve(points, self.faces.len())?;
            return Ok(Some(Self {
                faces: self.faces.clone(),
            }));
        }
        budget.reserve(points + self.faces.len() * 4, self.faces.len() + 1)?;
        let mut faces = Vec::with_capacity(self.faces.len() + 1);
        let mut cap = Vec::<DVec3>::with_capacity(self.faces.len() * 2);
        for face in &self.faces {
            let mut clipped = Vec::with_capacity(face.len() + 2);
            let mut previous = *face.last().ok_or("Static-prop box has an empty face")?;
            let mut before = signed(previous);
            for &point in face {
                budget.consume(1)?;
                let after = signed(point);
                if (before < 0.0) != (after < 0.0) {
                    let crossing = previous.lerp(point, before / (before - after));
                    if !crossing.is_finite() {
                        return Err(
                            "Static-prop leaf intersection exceeds finite arithmetic".into()
                        );
                    }
                    push(&mut clipped, crossing)?;
                    budget.consume(cap.len())?;
                    if !cap
                        .iter()
                        .any(|point| point.distance_squared(crossing) <= CLIP_EPSILON.powi(2))
                    {
                        push(&mut cap, crossing)?;
                    }
                }
                if after >= 0.0 {
                    push(&mut clipped, point)?;
                }
                previous = point;
                before = after;
            }
            clipped.dedup_by(|a, b| a.distance_squared(*b) <= CLIP_EPSILON.powi(2));
            if clipped.len() > 1
                && clipped[0].distance_squared(*clipped.last().unwrap()) <= CLIP_EPSILON.powi(2)
            {
                clipped.pop();
            }
            if !clipped.is_empty() {
                faces.push(clipped);
            }
        }
        if cap.len() > 2 {
            budget.consume(cap.len() * cap.len())?;
            let center = cap.iter().sum::<DVec3>() / cap.len() as f64;
            let normal = normal.normalize();
            let axis = if normal.x.abs() < 0.9 {
                DVec3::X
            } else {
                DVec3::Y
            };
            let u = normal.cross(axis).normalize();
            let v = normal.cross(u);
            cap.sort_unstable_by(|a, b| {
                let a = *a - center;
                let b = *b - center;
                a.dot(v)
                    .atan2(a.dot(u))
                    .total_cmp(&b.dot(v).atan2(b.dot(u)))
            });
        }
        if !cap.is_empty() {
            faces.push(cap);
        }
        Ok((!faces.is_empty()).then_some(Self { faces }))
    }

    fn touches(&self, mesh: &Mesh, budget: &mut Budget<'_>) -> Result<bool, String> {
        let count = self.faces.iter().map(Vec::len).sum::<usize>();
        let corners = || self.faces.iter().flatten().copied();
        let mut closest =
            mesh.centroid - corners().next().ok_or("Empty static-prop leaf fragment")?;
        let mut simplex = Vec::with_capacity(4);
        for _ in 0..64 {
            let distance = closest.length();
            if distance <= CLIP_EPSILON {
                return Ok(true);
            }
            budget.consume(mesh.points.len() + count)?;
            let direction = closest / distance;
            let support = extremum(mesh.points.iter().copied(), -direction)?
                - extremum(corners(), direction)?;
            // A positive support gap separates the entire mesh hull from the clipped leaf.
            if direction.dot(support) > CLIP_EPSILON {
                return Ok(false);
            }
            simplex.push(support);
            closest = nearest(&mut simplex)?;
        }
        Err("Static-prop mesh and leaf contact did not converge".into())
    }
}

fn extremum(points: impl Iterator<Item = DVec3>, direction: DVec3) -> Result<DVec3, String> {
    points
        .map(|point| (point.dot(direction), point))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, point)| point)
        .ok_or_else(|| "Static-prop contact has no support points".into())
}

// Reduce a GJK simplex to the vertex, edge or face closest to the origin.
fn nearest(simplex: &mut Vec<DVec3>) -> Result<DVec3, String> {
    let mut best = simplex[0];
    let mut keep = 1usize;
    let mut consider = |point: DVec3, mask| {
        if point.length_squared() < best.length_squared() {
            best = point;
            keep = mask;
        }
    };
    for (i, &a) in simplex.iter().enumerate() {
        consider(a, 1 << i);
        for (j, &b) in simplex[..i].iter().enumerate() {
            let edge = b - a;
            let pair = (1 << i) | (1 << j);
            if edge == DVec3::ZERO {
                continue;
            }
            let t = -a.dot(edge) / edge.length_squared();
            if t > 0.0 && t < 1.0 {
                consider(a + t * edge, pair);
            }
            for (k, &c) in simplex[..j].iter().enumerate() {
                let side = c - a;
                let normal = edge.cross(side);
                let area = normal.length_squared();
                if area == 0.0 {
                    continue;
                }
                let u = side.cross(a).dot(normal) / area;
                let v = a.cross(edge).dot(normal) / area;
                if u > 0.0 && v > 0.0 && u + v < 1.0 {
                    consider(a + u * edge + v * side, pair | (1 << k));
                }
            }
        }
    }
    if let &[a, b, c, d] = simplex.as_slice() {
        let basis = glam::DMat3::from_cols(b - a, c - a, d - a);
        if basis.determinant() != 0.0 {
            let weights = basis.inverse() * -a;
            if weights.is_finite() && weights.min_element() >= 0.0 && weights.element_sum() <= 1.0 {
                let residual = a + basis * weights;
                if residual.length() > CLIP_EPSILON {
                    return Err("Unstable static-prop mesh contact".into());
                }
                return Ok(residual);
            }
        }
    }
    simplex.retain(|_| {
        let retain = keep & 1 != 0;
        keep >>= 1;
        retain
    });
    Ok(best)
}

impl Space {
    pub(super) fn meshes(
        &mut self,
        clouds: Vec<Box<[DVec3]>>,
        control: &Control,
    ) -> Result<Vec<Mesh>, String> {
        let mut budget = Budget {
            work: &mut self.work,
            points: &mut self.clipped_points,
            control,
        };
        clouds
            .into_iter()
            .map(|points| {
                budget.consume(points.len())?;
                budget.charge_points(points.len())?;
                let mut low = *points.first().ok_or("Empty static-prop mesh")?;
                let mut high = low;
                let mut sum = DVec3::ZERO;
                for &point in &points {
                    low = low.min(point);
                    high = high.max(point);
                    sum += point;
                }
                Ok(Mesh {
                    center: (low + high) * 0.5,
                    radius: (high - low) * 0.5 + DVec3::splat(LEAF_BIAS),
                    centroid: sum / points.len() as f64,
                    points,
                })
            })
            .collect()
    }

    pub(super) fn prop_leaves(
        &mut self,
        meshes: &[Mesh],
        transform: glam::DAffine3,
        control: &Control,
    ) -> Result<Vec<u16>, String> {
        let mut budget = Budget {
            work: &mut self.work,
            points: &mut self.clipped_points,
            control,
        };
        let mut leaves = std::collections::BTreeSet::new();
        let to_local = transform.matrix3.transpose();
        for mesh in meshes {
            let far = transform.transform_point3(mesh.center).abs()
                + transform.matrix3.abs() * mesh.radius;
            if !crate::map::within_compile_bounds(far) {
                budget.consume(mesh.points.len())?;
                if mesh.points.iter().any(|&point| {
                    !crate::map::within_compile_bounds(transform.transform_point3(point))
                }) {
                    return Err(format!(
                        "Transformed mesh vertices must fit ±{MAX_COMPILE_COORD} units"
                    ));
                }
            }
            let mut pending = vec![(self.head, None::<Hull>, true)];
            while let Some((index, fragment, contains_centroid)) = pending.pop() {
                budget.consume(1)?;
                if index < 0 {
                    let index = (-i64::from(index) - 1) as usize;
                    let leaf = self
                        .leaves
                        .get(index)
                        .ok_or("Invalid static-prop leaf reference")?;
                    if leaf.contents & contents::SOLID != 0 {
                        continue;
                    }
                    let index = u16::try_from(index)
                        .map_err(|_| "Static-prop leaf index exceeds the native limit")?;
                    if !leaves.contains(&index)
                        && (contains_centroid
                            || fragment
                                .as_ref()
                                .ok_or("Static-prop leaf lacks its clipped fragment")?
                                .touches(mesh, &mut budget)?)
                    {
                        leaves.insert(index);
                    }
                    continue;
                }
                let node = self
                    .nodes
                    .get(index as usize)
                    .ok_or("Invalid static-prop node reference")?;
                let plane = self
                    .planes
                    .get(node.plane as usize)
                    .ok_or("Invalid static-prop plane reference")?;
                let world = DVec3::from_array(plane.normal.map(f64::from));
                let normal = to_local * world;
                let distance = f64::from(plane.dist) - world.dot(transform.translation);
                if !normal.is_finite() || !distance.is_finite() || normal.length_squared() == 0.0 {
                    return Err(
                        "Static-prop leaf clipping needs finite nondegenerate planes".into(),
                    );
                }
                let offset = normal.dot(mesh.center) - distance;
                let bias = LEAF_BIAS * world.abs().element_sum();
                let extent = normal.abs().dot(mesh.radius) + bias;
                if offset.abs() > extent {
                    pending.push((
                        node.children[usize::from(offset < 0.0)],
                        fragment,
                        contains_centroid,
                    ));
                    continue;
                }
                let hull = match fragment {
                    Some(hull) => hull,
                    None => Hull::from_mesh(mesh, &mut budget)?,
                };
                for (child, normal, distance) in [
                    (node.children[0], normal, distance - bias),
                    (node.children[1], -normal, -distance - bias),
                ] {
                    if let Some(clipped) = hull.clip(normal, distance, &mut budget)? {
                        pending.push((
                            child,
                            Some(clipped),
                            contains_centroid && normal.dot(mesh.centroid) >= distance,
                        ));
                    }
                }
            }
        }
        if leaves.is_empty() {
            return Err("Static-prop mesh hulls do not touch any open world leaves".into());
        }
        Ok(leaves.into_iter().collect())
    }
}
