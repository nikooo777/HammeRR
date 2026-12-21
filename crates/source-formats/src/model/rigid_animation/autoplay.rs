use std::io;

use glam::{DAffine3, DMat3, DQuat};

use super::{
    AUTOPLAY, DELTA, LocalPose, Parameters, PoseGrid, Reader, Table, invalid, validate_sequence,
};

const POST: i32 = 0x10;
const HIDDEN: i32 = 0x400;

pub(super) fn starting_pose(
    reader: &Reader<'_>,
    bones: &Table,
    animations: &Table,
    parameters: &mut Parameters,
    layers: &[usize],
) -> io::Result<Vec<DAffine3>> {
    let defaults = vec![LocalPose::IDENTITY; bones.len];
    let mut combined = vec![DAffine3::IDENTITY; bones.len];
    for &layer in layers {
        if reader.int(layer + 12)? & !HIDDEN != (DELTA | AUTOPLAY | POST)
            || reader.int(layer + 112)? != 0
            || reader.int(layer + 116)? != 0
        {
            return Err(invalid("Model preview needs additive POST autoplay layers"));
        }
        validate_sequence(reader, layer, false)?;
        let grid = PoseGrid::read(reader, bones, animations, parameters, layer, DELTA)?;
        let pose = grid.fixed_pose(reader, bones, &defaults)?;
        for ((bone, delta), weight) in combined.iter_mut().zip(pose).zip(grid.weights) {
            if weight > 0.0 {
                bone.matrix3 *= post_rotation(delta.rotation, weight);
                bone.translation += delta.translation * f64::from(weight);
            }
        }
    }
    Ok(combined)
}

fn post_rotation(rotation: DQuat, weight: f32) -> DMat3 {
    let q = rotation.as_quat();
    let sine = q.xyz().length().min(1.0);
    let scaled = (sine.asin() * weight).sin();
    let xyz = q.xyz() * (scaled / (sine + f32::EPSILON));
    let w = (1.0 - scaled * scaled).sqrt();
    let w = if q.w < 0.0 { -w } else { w };
    DMat3::from_quat(glam::Quat::from_vec4(xyz.extend(w)).as_dquat().normalize())
}
