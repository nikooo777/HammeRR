use std::collections::{BTreeMap, BTreeSet};
use std::io;

use glam::{DAffine3, DMat3, DVec3};

use super::{CollisionContents, ConvexHull, bones, invalid, reader::Reader};
use crate::mdl::{self, ModelHeader};

mod metadata;

pub const MAX_PHY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PARTS: usize = 24;
const MAX_HULLS: usize = 128;
const MAX_HULL_TRIANGLES: usize = 512;
const MAX_TRIANGLES: usize = 16_384;
const MAX_COORDINATE: f64 = 65_536.0;
const RIGID_TOLERANCE: f64 = 0.001;

#[derive(Debug)]
pub struct PhysicsRig {
    pub parts: Vec<PhysicsPart>,
    checksum: i32,
    bone_indices: Vec<usize>,
}

#[derive(Debug)]
pub struct PhysicsPart {
    pub name: String,
    pub hulls: Vec<ConvexHull>,
    pub mass: f64,
    pub bind: DAffine3,
    pub joint: Option<PhysicsJoint>,
}

#[derive(Clone, Copy, Debug)]
pub struct PhysicsJoint {
    pub parent: usize,
    pub min_degrees: DVec3,
    pub max_degrees: DVec3,
}

impl PhysicsRig {
    pub fn read(mdl: &[u8], phy: &[u8]) -> io::Result<Self> {
        if phy.len() > MAX_PHY_BYTES {
            return Err(invalid("Physics rig PHY exceeds 4 MiB"));
        }
        let header = ModelHeader::parse(mdl)?;
        let mut bodies = Vec::new();
        let (count, text) = mdl::physics_convex_parts(phy, header.checksum, |body| {
            if bodies.len() == MAX_PARTS {
                return Err(invalid("Physics rig exceeds 24 bodies"));
            }
            bodies.push(body);
            Ok(())
        })?;
        if count > 1 && header.is_static_prop() {
            return Err(invalid("Articulated collision requires a skinned MDL"));
        }
        let solid_data = metadata::read(text, count)?;
        let reader = Reader::new(mdl, 336)?;
        let table = reader.bones(bones::MAX_BONES)?;
        let mut bone_names = BTreeMap::new();
        if count > 1 {
            for index in 0..table.len {
                let base = table.at(index)?;
                let name = bone_name(&reader, base)?;
                if bone_names
                    .insert(name.to_ascii_lowercase(), index)
                    .is_some()
                {
                    return Err(invalid("Articulated MDL bone names must be unique"));
                }
            }
        }
        let contents = CollisionContents::read(mdl)?;
        let mut parts = Vec::with_capacity(count);
        let mut bone_indices = Vec::new();
        let mut hull_count = 0;
        let mut triangle_count = 0;
        for (index, (body, data)) in bodies.into_iter().zip(solid_data).enumerate() {
            let (bone_slot, bind) = if count == 1 {
                (0, DAffine3::IDENTITY)
            } else {
                let bone = *bone_names
                    .get(&data.name.to_ascii_lowercase())
                    .ok_or_else(|| {
                        invalid(&format!("PHY body {} has no named MDL bone", data.name))
                    })?;
                let base = table.at(bone)?;
                if reader.count(base + 172, count - 1)? != index {
                    return Err(invalid(&format!(
                        "PHY body {} disagrees with its MDL physics bone index",
                        data.name
                    )));
                }
                bone_indices.push(bone);
                (bone + 1, bone_bind(&reader, base)?)
            };
            let hulls = contents.solid_hulls(body, |slot, triangles| {
                if slot != bone_slot {
                    return Err(invalid("Physics convex is attached to a different MDL bone"));
                }
                hull_count += 1;
                triangle_count += triangles;
                if hull_count > MAX_HULLS
                    || triangles > MAX_HULL_TRIANGLES
                    || triangle_count > MAX_TRIANGLES
                {
                    return Err(invalid("Physics rig exceeds 128 hulls, 512 triangles per hull or 16384 total triangles"));
                }
                Ok(())
            }).map_err(|error| invalid(&format!("PHY body {}: {error}", data.name)))?;
            for hull in &hulls {
                validate_hull(hull)
                    .map_err(|error| invalid(&format!("PHY body {}: {error}", data.name)))?;
            }
            parts.push(PhysicsPart {
                name: data.name,
                hulls,
                mass: data.mass,
                bind,
                joint: data.joint,
            });
        }
        Ok(Self {
            parts,
            checksum: header.checksum,
            bone_indices,
        })
    }

    pub(super) fn bone_overrides(
        &self,
        header: ModelHeader,
        reader: &Reader<'_>,
        model_poses: &[DAffine3],
    ) -> io::Result<Vec<Option<DAffine3>>> {
        if header.is_static_prop()
            || header.checksum != self.checksum
            || self.bone_indices.len() < 2
            || self.bone_indices.len() != self.parts.len()
            || self.bone_indices.len() != model_poses.len()
        {
            return Err(invalid(
                "Physics pose requires one model-space transform per body of its articulated MDL",
            ));
        }
        let table = reader.bones(bones::MAX_BONES)?;
        let mut overrides = vec![None; table.len];
        for ((&bone, part), &pose) in self.bone_indices.iter().zip(&self.parts).zip(model_poses) {
            let base = table.at(bone)?;
            if !bone_name(reader, base)?.eq_ignore_ascii_case(&part.name)
                || bone_bind(reader, base)? != part.bind
            {
                return Err(invalid("Physics pose MDL no longer matches its rig bones"));
            }
            check_rigid(pose)?;
            overrides[bone] = Some(pose);
        }
        Ok(overrides)
    }
}

fn bone_name(reader: &Reader<'_>, base: usize) -> io::Result<String> {
    let name = reader.string(reader.relative(base, 0)?)?;
    if name.is_empty() {
        return Err(invalid("Articulated MDL bone name cannot be empty"));
    }
    Ok(name)
}

fn check_rigid(pose: DAffine3) -> io::Result<()> {
    let matrix = pose.matrix3;
    if !pose.is_finite()
        || pose.translation.abs().max_element() > MAX_COORDINATE
        || !(matrix.transpose() * matrix).abs_diff_eq(DMat3::IDENTITY, RIGID_TOLERANCE)
        || (matrix.determinant() - 1.0).abs() > RIGID_TOLERANCE
    {
        return Err(invalid(
            "Physics bone transform must be finite, bounded and rigid",
        ));
    }
    Ok(())
}

fn bone_bind(reader: &Reader<'_>, base: usize) -> io::Result<DAffine3> {
    let inverse_bind = reader.affine(base + 96)?;
    check_rigid(inverse_bind)?;
    let bind = inverse_bind.inverse();
    check_rigid(bind)?;
    Ok(bind)
}

fn point_key(point: glam::Vec3) -> [u32; 3] {
    point.to_array().map(|coordinate| {
        if coordinate == 0.0 {
            0
        } else {
            coordinate.to_bits()
        }
    })
}

fn validate_hull(hull: &ConvexHull) -> io::Result<()> {
    let mut points = BTreeSet::new();
    let mut edges = BTreeSet::new();
    for triangle in &hull.triangles {
        let keys = triangle.map(point_key);
        points.extend(keys);
        for edge in [(keys[0], keys[1]), (keys[1], keys[2]), (keys[2], keys[0])] {
            if !edges.insert(edge) {
                return Err(invalid("Physics convex repeats an oriented edge"));
            }
        }
    }
    if points.len() < 4 || edges.iter().any(|&(a, b)| !edges.contains(&(b, a))) {
        return Err(invalid("Physics convex has no closed triangle boundary"));
    }
    let points = points
        .into_iter()
        .map(|coordinates| {
            DVec3::from_array(coordinates.map(|bits| f64::from(f32::from_bits(bits))))
        })
        .collect::<Vec<_>>();
    let extent = points
        .iter()
        .map(|point| point.abs().max_element())
        .fold(0.0_f64, f64::max);
    if extent > MAX_COORDINATE {
        return Err(invalid(
            "Physics convex vertex exceeds ±65536 local coordinates",
        ));
    }
    let center = points.iter().sum::<DVec3>() / points.len() as f64;
    let roundoff = 16.0 * f64::from(f32::EPSILON) * extent.max(1.0);
    for triangle in &hull.triangles {
        let [a, b, c] = triangle.map(|point| point.as_dvec3());
        let normal = (b - a)
            .cross(c - a)
            .try_normalize()
            .ok_or_else(|| invalid("Physics convex has a collapsed triangle"))?;
        if normal.dot(center - a) <= roundoff
            || points
                .iter()
                .any(|&point| normal.dot(point - a) < -roundoff)
        {
            return Err(invalid(
                "Physics hull must have solid convex volume and native triangle winding",
            ));
        }
    }
    Ok(())
}
