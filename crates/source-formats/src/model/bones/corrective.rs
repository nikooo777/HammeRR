use std::io;

use glam::{DAffine3, DQuat, EulerRot, Mat3, Vec3, Vec4};

use super::{Reader, invalid, rigid, unit_quaternion};

const ALWAYS_PROCEDURAL: i32 = 0x04;
const QUAT_INTERP: i32 = 2;
const TRIGGER_BYTES: usize = 48;
const MAX_TRIGGERS: usize = 32;

pub(super) struct Corrective {
    pub control: usize,
    triggers: Vec<Trigger>,
}

struct Trigger {
    inverse_tolerance: f32,
    target: Vec4,
    position: Vec3,
    rotation: Vec4,
}

// Source uses the weighted quaternion directly, without normalizing it.
fn rotation_matrix(q: Vec4) -> Mat3 {
    let [x, y, z, w] = q.to_array();
    let cross = Mat3::from_cols(
        Vec3::new(0.0, z, -y),
        Vec3::new(-z, 0.0, x),
        Vec3::new(y, -x, 0.0),
    );
    Mat3::IDENTITY + (cross * cross + cross * w) * 2.0
}

fn trigger_zero(q: Vec4) -> Mat3 {
    let m = rotation_matrix(q);
    let (forward, left, up) = (m.x_axis, m.y_axis, m.z_axis);
    let xy = forward.truncate().length();
    let (yaw, roll) = if xy > 0.001 {
        (forward.y.atan2(forward.x), left.z.atan2(up.z))
    } else {
        ((-left.x).atan2(left.y), 0.0)
    };
    Mat3::from_euler(EulerRot::ZYX, yaw, (-forward.z).atan2(xy), roll)
}

fn squared_length(q: Vec4) -> f32 {
    (q * q).to_array().into_iter().sum()
}

impl Corrective {
    pub fn read(reader: &Reader<'_>, bone: usize, index: usize) -> io::Result<Option<Self>> {
        if reader.int(bone + 160)? & ALWAYS_PROCEDURAL == 0 {
            return Ok(None);
        }
        if reader.int(bone + 164)? != QUAT_INTERP {
            return Err(invalid(
                "Ragdoll pose needs a supported quaternion corrective bone",
            ));
        }
        if reader.int(bone + 168)? < super::super::reader::BONE_BYTES as i32 {
            return Err(invalid("Invalid MDL corrective bone offset"));
        }
        let base = reader.relative(bone, 168)?;
        let control = reader.count(base, index)?;
        if control >= index || reader.int(base + 8)? < 12 {
            return Err(invalid(
                "MDL corrective needs a preceding control and valid triggers",
            ));
        }
        let table = reader.table(base, 4, 8, TRIGGER_BYTES, MAX_TRIGGERS)?;
        if table.len == 0 {
            return Err(invalid("MDL corrective bone has no triggers"));
        }
        let mut triggers = Vec::with_capacity(table.len);
        for i in 0..table.len {
            let start = table.at(i)?;
            let inverse_tolerance = reader.float(start)?;
            if inverse_tolerance <= 0.0 {
                return Err(invalid("MDL corrective trigger needs a positive tolerance"));
            }
            triggers.push(Trigger {
                inverse_tolerance,
                target: Vec4::from(unit_quaternion(reader, start + 4)?.as_quat()),
                position: reader.vector(start + 20)?.into(),
                rotation: Vec4::from(unit_quaternion(reader, start + 32)?.as_quat()),
            });
        }
        Ok(Some(Self { control, triggers }))
    }

    pub fn local(&self, parent: DAffine3, control: DAffine3) -> io::Result<DAffine3> {
        if !rigid(&parent) || !rigid(&control) {
            return Err(invalid("MDL corrective needs a rigid control and parent"));
        }
        let source = Vec4::from(
            DQuat::from_mat3(&(parent.matrix3.transpose() * control.matrix3))
                .normalize()
                .as_quat(),
        );
        let mut weights = [0.0; MAX_TRIGGERS];
        let mut total = 0.0;
        for (weight, trigger) in weights.iter_mut().zip(&self.triggers) {
            let dot = trigger.target.dot(source).abs().min(1.0);
            *weight = (1.0 - 2.0 * dot.acos() * trigger.inverse_tolerance).max(0.0);
            total += *weight;
        }
        if f64::from(total) <= 0.001 {
            let first = &self.triggers[0];
            return Ok(DAffine3::from_mat3_translation(
                trigger_zero(first.rotation).as_dmat3(),
                first.position.as_dvec3(),
            ));
        }
        let mut rotation = Vec4::ZERO;
        let mut position = Vec3::ZERO;
        for (weight, trigger) in weights.into_iter().zip(&self.triggers) {
            if weight == 0.0 {
                continue;
            }
            if squared_length(trigger.rotation - rotation)
                > squared_length(trigger.rotation + rotation)
            {
                rotation = -rotation;
            }
            let fraction = weight * total.recip();
            rotation += fraction * trigger.rotation;
            position += fraction * trigger.position;
        }
        Ok(DAffine3::from_mat3_translation(
            rotation_matrix(rotation).as_dmat3(),
            position.as_dvec3(),
        ))
    }
}
