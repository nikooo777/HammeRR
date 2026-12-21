use std::io;

use glam::{DAffine3, DMat3, DQuat, DVec3, Vec4};

use super::{invalid, reader::Reader};

mod corrective;
use corrective::Corrective;

pub(super) const MAX_BONES: usize = 256;
const WEIGHT_EPSILON: f64 = 4.0 * f32::EPSILON as f64;
const MAX_SKIN_INFLUENCES: usize = 3;
pub(super) const MAX_SKIN_COORDINATE: f64 = 65_536.0;

pub(super) fn rigid(transform: &DAffine3) -> bool {
    let basis = transform.matrix3;
    transform.is_finite()
        && (basis.transpose() * basis).abs_diff_eq(DMat3::IDENTITY, 0.001)
        && (basis.determinant() - 1.0).abs() <= 0.001
}

pub(super) fn validate_animation_skinning(skinning: &[DAffine3]) -> io::Result<()> {
    if skinning
        .iter()
        .any(|bone| !rigid(bone) || bone.translation.abs().max_element() > MAX_SKIN_COORDINATE)
    {
        return Err(invalid(
            "Animated mesh needs finite rigid bone bind transforms",
        ));
    }
    Ok(())
}

pub(super) fn bone_name(reader: &Reader<'_>, base: usize) -> io::Result<String> {
    let name = reader.string(reader.relative(base, 0)?)?;
    if name.is_empty() {
        return Err(invalid("MDL bone name cannot be empty"));
    }
    Ok(name)
}

pub(super) fn unit_quaternion(reader: &Reader<'_>, offset: usize) -> io::Result<DQuat> {
    let q = DQuat::from_xyzw(
        f64::from(reader.float(offset)?),
        f64::from(reader.float(offset + 4)?),
        f64::from(reader.float(offset + 8)?),
        f64::from(reader.float(offset + 12)?),
    );
    if (q.length_squared() - 1.0).abs() > 0.01 {
        return Err(invalid("MDL bone quaternion must be unit length"));
    }
    Ok(q)
}

pub(super) fn local_pose(reader: &Reader<'_>, base: usize) -> io::Result<(DQuat, DVec3)> {
    let position = DVec3::from_array(reader.vector(base + 32)?.map(f64::from));
    let rotation = unit_quaternion(reader, base + 44)?;
    Ok((rotation.normalize(), position))
}

pub(super) fn align_quaternion(reference: Vec4, rotation: Vec4) -> Vec4 {
    let squared_length = |q: Vec4| (q * q).to_array().into_iter().sum::<f32>();
    if squared_length(reference - rotation) > squared_length(reference + rotation) {
        -rotation
    } else {
        rotation
    }
}

struct Bone {
    parent: Option<usize>,
    transform: Transform,
}

enum Transform {
    Local(DAffine3),
    Physics(DAffine3),
    Procedural(Corrective),
}

fn resolve(
    index: usize,
    bones: &[Bone],
    global: &mut [DAffine3],
    state: &mut [u8],
) -> io::Result<DAffine3> {
    match state[index] {
        2 => return Ok(global[index]),
        1 => return Err(invalid("MDL bone dependencies contain a cycle")),
        _ => {}
    }
    state[index] = 1;
    let parent = bones[index]
        .parent
        .map(|id| resolve(id, bones, global, state))
        .transpose()?;
    global[index] = match &bones[index].transform {
        Transform::Physics(pose) => *pose,
        Transform::Local(local) => parent.map_or(*local, |pose| pose * *local),
        Transform::Procedural(procedure) => {
            let control = procedure.control;
            let base = bones[control]
                .parent
                .ok_or_else(|| invalid("A corrective control needs a parent bone"))?;
            let driven = resolve(control, bones, global, state)?;
            let parent = parent.ok_or_else(|| invalid("A corrective bone needs a parent"))?;
            parent * procedure.local(global[base], driven)?
        }
    };
    state[index] = 2;
    Ok(global[index])
}

pub struct Reference {
    pub skinning: Vec<DAffine3>,
    pub poses: Vec<DAffine3>,
    pub(super) root: Option<(usize, DAffine3)>,
}

pub fn reference(reader: &Reader<'_>) -> io::Result<Reference> {
    reference_with_overrides(reader, &[])
}

pub(super) fn reference_with_overrides(
    reader: &Reader<'_>,
    overrides: &[Option<DAffine3>],
) -> io::Result<Reference> {
    let bones = reader.bones(MAX_BONES)?;
    if bones.len == 0 {
        return Err(invalid(
            "Reference-pose models need a bounded bone hierarchy",
        ));
    }
    if !overrides.is_empty() && overrides.len() != bones.len {
        return Err(invalid("Physics pose does not match the MDL bone table"));
    }
    let mut hierarchy = Vec::with_capacity(bones.len);
    let mut inverse_bind = Vec::with_capacity(bones.len);
    for index in 0..bones.len {
        let base = bones.at(index)?;
        let parent = match reader.int(base + 4)? {
            -1 => None,
            parent if parent >= 0 && (parent as usize) < bones.len => Some(parent as usize),
            _ => return Err(invalid("MDL bone parent is outside its hierarchy")),
        };
        let (rotation, position) = local_pose(reader, base)?;
        let local = Transform::Local(DAffine3::from_rotation_translation(rotation, position));
        let transform = match overrides.get(index) {
            None => local,
            Some(Some(pose)) => Transform::Physics(*pose),
            Some(None) if parent.is_none() => {
                return Err(invalid(
                    "Physics pose has an MDL bone tree without a posed root",
                ));
            }
            Some(None) => match Corrective::read(reader, base, index)? {
                Some(corrective) => Transform::Procedural(corrective),
                None => local,
            },
        };
        hierarchy.push(Bone { parent, transform });
        inverse_bind.push(reader.affine(base + 96)?);
    }
    let mut global = vec![DAffine3::IDENTITY; bones.len];
    let mut state = vec![0; bones.len];
    for index in 0..bones.len {
        resolve(index, &hierarchy, &mut global, &mut state)?;
    }
    let skinning = global
        .iter()
        .zip(inverse_bind)
        .map(|(pose, bind)| *pose * bind)
        .collect();
    let mut roots = hierarchy
        .iter()
        .enumerate()
        .filter(|(_, bone)| bone.parent.is_none());
    let root = match (roots.next(), roots.next()) {
        (Some((index, _)), None) if rigid(&global[index]) => Some((index, global[index])),
        _ => None,
    };
    Ok(Reference {
        skinning,
        poses: global,
        root,
    })
}

#[derive(Debug)]
pub(super) struct VertexWeights {
    weights: [f32; MAX_SKIN_INFLUENCES],
    bones: [u8; MAX_SKIN_INFLUENCES],
    count: u8,
}

impl VertexWeights {
    pub(super) fn read(reader: &Reader<'_>, offset: usize, bones: usize) -> io::Result<Self> {
        let count = usize::from(reader.byte(offset + 15)?);
        if !(1..=MAX_SKIN_INFLUENCES).contains(&count) {
            return Err(invalid("VVD vertices need one to three bone weights"));
        }
        let mut result = Self {
            weights: [0.0; MAX_SKIN_INFLUENCES],
            bones: [0; MAX_SKIN_INFLUENCES],
            count: count as u8,
        };
        for index in 0..count {
            let weight = reader.float(offset + index * 4)?;
            if !(-WEIGHT_EPSILON..=1.0 + WEIGHT_EPSILON).contains(&f64::from(weight)) {
                return Err(invalid(
                    "VVD bone weights exceed unit-range precision tolerance",
                ));
            }
            let bone = reader.byte(offset + 12 + index)?;
            if usize::from(bone) >= bones {
                return Err(invalid("VVD bone index is outside the model hierarchy"));
            }
            result.weights[index] = weight;
            result.bones[index] = bone;
        }
        if (result.total() - 1.0).abs() > 0.001 {
            return Err(invalid(
                "VVD vertex weights must sum to one within precision tolerance",
            ));
        }
        Ok(result)
    }

    pub(super) fn for_animation(mut self) -> io::Result<Self> {
        if (self.total() - 1.0).abs() > WEIGHT_EPSILON {
            return Err(invalid(
                "Animated VVD weights must sum to one within float precision",
            ));
        }
        if self.count == 1 {
            // StudioRender selects the one matrix directly.
            self.weights[0] = 1.0;
            return Ok(self);
        }
        for (index, (bone, weight)) in self.influences().enumerate() {
            if !(0.0..=1.0).contains(&weight) || self.bones[..index].contains(&(bone as u8)) {
                return Err(invalid(
                    "Animated VVD vertices need distinct bones with nonnegative unit-range weights",
                ));
            }
        }
        Ok(self)
    }

    fn total(&self) -> f64 {
        self.weights.iter().copied().map(f64::from).sum()
    }

    pub(super) fn influences(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.bones[..usize::from(self.count)]
            .iter()
            .copied()
            .map(usize::from)
            .zip(self.weights.map(f64::from))
    }

    pub(super) fn vertex(
        &self,
        transforms: &[DAffine3],
        position: [f32; 3],
        normal: [f32; 3],
    ) -> io::Result<([f32; 3], [f32; 3])> {
        let position = DVec3::from_array(position.map(f64::from));
        let normal = DVec3::from_array(normal.map(f64::from));
        let mut point = DVec3::ZERO;
        let mut direction = DVec3::ZERO;
        for (bone, weight) in self.influences() {
            let transform = transforms[bone];
            point += transform.transform_point3(position) * weight;
            direction += transform.transform_vector3(normal) * weight;
        }
        if !point.is_finite() || point.abs().max_element() > MAX_SKIN_COORDINATE {
            return Err(invalid(
                "VVD skinned position exceeds model coordinate bounds",
            ));
        }
        Ok((point.as_vec3().to_array(), normalized_direction(direction)?))
    }

    pub(super) fn tangent(
        &self,
        transforms: &[DAffine3],
        [x, y, z, sign]: [f32; 4],
    ) -> io::Result<[f32; 4]> {
        let tangent = DVec3::new(f64::from(x), f64::from(y), f64::from(z));
        let mut direction = DVec3::ZERO;
        for (bone, weight) in self.influences() {
            direction += transforms[bone].transform_vector3(tangent) * weight;
        }
        let [x, y, z] = normalized_direction(direction)?;
        Ok([x, y, z, sign])
    }
}

fn normalized_direction(direction: DVec3) -> io::Result<[f32; 3]> {
    if direction == DVec3::ZERO {
        return Ok([0.0; 3]);
    }
    direction
        .try_normalize()
        .map(|direction| direction.as_vec3().to_array())
        .ok_or_else(|| invalid("VVD skinned normal or tangent cannot be normalized"))
}
