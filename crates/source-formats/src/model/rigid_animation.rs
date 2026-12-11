use std::{ffi::CStr, io};

use glam::{DAffine3, DMat3, DQuat, DVec3, Vec3};

use super::{bones, invalid, reader::Reader};
use crate::mdl::ModelHeader;

const MDL_HEADER_BYTES: usize = 408;
const BONE_BYTES: usize = 216;
const SEQUENCE_BYTES: usize = 212;
const ANIMATION_BYTES: usize = 100;
const EVENT_BYTES: usize = 80;
const VVD_HEADER_BYTES: usize = 64;
const VVD_VERTEX_BYTES: usize = 48;
const MAX_SEQUENCES: usize = 256;
const MAX_ANIMATIONS: usize = 256;
pub const MAX_RIGID_ANIMATION_FRAMES: usize = 4096;
const MAX_EVENTS: usize = 32;
const MAX_VERTICES: usize = 16_384;
const MAX_MODEL_COORDINATE: f32 = 65_536.0;
const AUTOPLAY: i32 = 0x08;
const NAMED_EVENT: i32 = 0x400;
const ANIMATED_POSITION: u8 = 0x04;
const ANIMATED_ROTATION: u8 = 0x08;

#[derive(Debug)]
pub struct RigidAnimation {
    root_reference: DAffine3,
    root_start: DAffine3,
    fps: f64,
    translations: Box<[DVec3]>,
}

impl RigidAnimation {
    pub fn parse(mdl: &[u8], vvd: &[u8], sequence_name: &str) -> io::Result<Self> {
        let header = ModelHeader::parse(mdl)?;
        let reader = Reader::new(mdl, MDL_HEADER_BYTES)?;
        if reader.int(4)? != 44 || header.is_static_prop() {
            return Err(invalid("Rigid animation needs a non-static version 44 MDL"));
        }
        for offset in [164, 260, 268, 276, 284, 300, 320, 336, 352, 384, 400] {
            if reader.int(offset)? != 0 {
                return Err(invalid(
                    "Rigid animation requires local bones without procedural deformation, IK or external models",
                ));
            }
        }
        let animation_name = reader.count(348, mdl.len())?;
        if animation_name != 0 && !reader.string(animation_name)?.is_empty() {
            return Err(invalid("Rigid animation requires embedded animation data"));
        }
        let bone = root_bone(&reader)?;
        let reference = bones::reference(&reader)?;
        let skinning = reference.skinning[0];
        if !skinning.matrix3.abs_diff_eq(DMat3::IDENTITY, 0.001)
            || skinning.translation.abs().max_element() > 0.01
        {
            return Err(invalid(
                "Rigid animation requires a unit root bind transform",
            ));
        }
        let root_reference = reference.poses[0];

        let sequence = sequence(&reader, sequence_name)?;
        let animations = reader.table(0, 180, 184, ANIMATION_BYTES, MAX_ANIMATIONS)?;
        let blend = usize::from(reader.short(reader.relative(sequence, 60)?)?);
        let animation = animations.at(blend)?;
        let (fps, frames, start) = animation_info(&reader, animation)?;
        let (root_start, translations) = root_track(&reader, bone, start, frames, root_reference)?;
        rigid_vertices(vvd, header.checksum)?;
        Ok(Self {
            root_reference,
            root_start,
            fps,
            translations,
        })
    }

    pub fn duration(&self) -> f64 {
        (self.translations.len() - 1) as f64 / self.fps
    }

    pub fn root_reference(&self) -> DAffine3 {
        self.root_reference
    }

    pub fn root_start(&self) -> DAffine3 {
        self.root_start
    }

    pub fn translations(&self) -> &[DVec3] {
        &self.translations
    }
}

fn root_bone(reader: &Reader<'_>) -> io::Result<usize> {
    if reader.int(156)? != 1 {
        return Err(invalid("Rigid animation needs exactly one bone"));
    }
    let base = reader.table(0, 156, 160, BONE_BYTES, 1)?.at(0)?;
    if base < MDL_HEADER_BYTES
        || reader.int(base + 4)? != -1
        || reader.int(base + 160)? & 0x1f != 0
        || reader.int(base + 164)? != 0
        || reader.int(base + 168)? != 0
    {
        return Err(invalid(
            "Rigid animation needs an ordinary unparented root bone",
        ));
    }
    for offset in (8..32).step_by(4) {
        if reader.int(base + offset)? != -1 {
            return Err(invalid("Rigid animation does not support bone controllers"));
        }
    }
    Ok(base)
}

fn sequence(reader: &Reader<'_>, name: &str) -> io::Result<usize> {
    let sequences = reader.table(0, 188, 192, SEQUENCE_BYTES, MAX_SEQUENCES)?;
    let mut selected = None;
    for index in 0..sequences.len {
        let base = sequences.at(index)?;
        if reader.int(base + 12)? & AUTOPLAY != 0 {
            return Err(invalid("Rigid animation does not support autoplay layers"));
        }
        let label = reader.string(reader.relative(base, 4)?)?;
        if label.eq_ignore_ascii_case(name) && selected.replace(base).is_some() {
            return Err(invalid("Rigid animation sequence name is ambiguous"));
        }
    }
    let base = selected.ok_or_else(|| invalid("Rigid animation sequence is unavailable"))?;
    if base < MDL_HEADER_BYTES
        || reader.relative(base, 0)? != 0
        || reader.int(base + 12)? != 0
        || reader.int(base + 56)? != 1
        || reader.int(base + 60)? <= 0
        || reader.int(base + 68)? != 1
        || reader.int(base + 72)? != 1
        || reader.int(base + 76)? != -1
        || reader.int(base + 80)? != -1
        || reader.int(base + 156)? <= 0
        || reader.float(reader.relative(base, 156)?)? != 1.0
    {
        return Err(invalid(
            "Rigid animation needs one unblended, non-looping sequence with unit bone weight",
        ));
    }
    for offset in [
        64, 100, 112, 116, 120, 136, 140, 144, 148, 160, 164, 180, 184,
    ] {
        if reader.int(base + offset)? != 0 {
            return Err(invalid(
                "Rigid animation does not support sequence movement, transitions, pose parameters, IK or layers",
            ));
        }
    }
    sound_events(reader, base)?;
    Ok(base)
}

fn sound_events(reader: &Reader<'_>, sequence: usize) -> io::Result<()> {
    let events = reader.table(sequence, 24, 28, EVENT_BYTES, MAX_EVENTS)?;
    for index in 0..events.len {
        let event = events.at(index)?;
        if reader.int(event + 4)? != 0
            || reader.int(event + 8)? != NAMED_EVENT
            || reader.int(event + 76)? <= 0
            || !(0.0..=1.0).contains(&reader.float(event)?)
            || CStr::from_bytes_until_nul(reader.bytes(event + 12, 64)?).is_err()
            || !matches!(
                reader.string(reader.relative(event, 76)?)?.as_str(),
                "AE_CL_PLAYSOUND" | "AE_CL_STOPSOUND"
            )
        {
            return Err(invalid(
                "Rigid animation only supports named client sound events",
            ));
        }
    }
    Ok(())
}

fn animation_info(reader: &Reader<'_>, base: usize) -> io::Result<(f64, usize, usize)> {
    let fps = reader.float(base + 8)?;
    let frames = reader.count(base + 16, MAX_RIGID_ANIMATION_FRAMES)?;
    if base < MDL_HEADER_BYTES
        || reader.relative(base, 0)? != 0
        || reader.int(base + 12)? != 0
        || frames < 2
        || !(1.0..=240.0).contains(&fps)
        || reader.int(base + 56)? < ANIMATION_BYTES as i32
    {
        return Err(invalid(
            "Rigid animation needs a bounded embedded frame stream",
        ));
    }
    for offset in [20, 52, 60, 64, 68, 72, 76, 80, 84, 88, 92] {
        if reader.int(base + offset)? != 0 {
            return Err(invalid(
                "Rigid animation does not support animation movement, sections, external data or IK",
            ));
        }
    }
    Ok((f64::from(fps), frames, reader.relative(base, 56)?))
}

fn root_track(
    reader: &Reader<'_>,
    bone: usize,
    start: usize,
    frames: usize,
    root_reference: DAffine3,
) -> io::Result<(DAffine3, Box<[DVec3]>)> {
    let flags = reader.byte(start + 1)?;
    if reader.byte(start)? != 0
        || reader.short(start + 2)? != 0
        || flags & ANIMATED_POSITION == 0
        || flags & !(ANIMATED_POSITION | ANIMATED_ROTATION) != 0
    {
        return Err(invalid(
            "Rigid animation needs one compressed root position track",
        ));
    }
    let rotation_start = start + 4;
    let has_rotation = flags & ANIMATED_ROTATION != 0;
    let position_start = rotation_start + usize::from(has_rotation) * 6;
    let data_start = position_start + 6;
    let mut positions = vec![Vec3::from_array(reader.vector(bone + 32)?); frames];
    decode_channels(
        reader,
        position_start,
        data_start,
        reader.vector(bone + 72)?,
        &mut positions,
    )?;
    let first = positions[0];
    if positions.iter().any(|position| {
        !position.is_finite()
            || position.abs().max_element() > MAX_MODEL_COORDINATE
            || (*position - first).abs().max_element() > MAX_MODEL_COORDINATE
    }) || positions.iter().all(|position| *position == first)
    {
        return Err(invalid(
            "Rigid animation needs finite, bounded root translation",
        ));
    }
    let rotation = if has_rotation {
        let mut angles = vec![Vec3::from_array(reader.vector(bone + 60)?); frames];
        decode_channels(
            reader,
            rotation_start,
            data_start,
            reader.vector(bone + 84)?,
            &mut angles,
        )?;
        let angle = angles[0];
        if !angle.is_finite() || angles.iter().any(|sample| *sample != angle) {
            return Err(invalid("Rigid animation requires constant root rotation"));
        }
        DQuat::from_rotation_z(f64::from(angle.z))
            * DQuat::from_rotation_y(f64::from(angle.y))
            * DQuat::from_rotation_x(f64::from(angle.x))
    } else {
        DQuat::from_mat3(&root_reference.matrix3)
    };
    let pose = DAffine3::from_rotation_translation(rotation, first.as_dvec3());
    let translations = positions
        .into_iter()
        .map(|position| position.as_dvec3() - first.as_dvec3())
        .collect();
    Ok((pose, translations))
}

fn decode_channels(
    reader: &Reader<'_>,
    pointers: usize,
    data_start: usize,
    scales: [f32; 3],
    frames: &mut [Vec3],
) -> io::Result<()> {
    for (axis, scale) in scales.into_iter().enumerate() {
        let offset = reader.short(pointers + axis * 2)? as i16;
        if offset == 0 {
            continue;
        }
        let mut head = pointers
            .checked_add_signed(isize::from(offset))
            .filter(|head| offset > 0 && *head >= data_start)
            .ok_or_else(|| invalid("Rigid animation channel offset is out of range"))?;
        if reader.byte(head + 1)? == 1 {
            return Err(invalid(
                "Rigid animation does not support a one-sample first channel run",
            ));
        }
        let mut remaining = &mut *frames;
        while !remaining.is_empty() {
            let valid = usize::from(reader.byte(head)?);
            let count = usize::from(reader.byte(head + 1)?);
            if valid == 0 || valid > count || count > remaining.len() {
                return Err(invalid("Rigid animation channel run is out of range"));
            }
            reader.bytes(head + 2, valid * 2)?;
            let (run, tail) = remaining.split_at_mut(count);
            for (index, frame) in run.iter_mut().enumerate() {
                let value = reader.short(head + 2 + index.min(valid - 1) * 2)? as i16;
                frame[axis] += f32::from(value) * scale;
            }
            remaining = tail;
            head += (valid + 1) * 2;
        }
    }
    Ok(())
}

fn rigid_vertices(data: &[u8], checksum: i32) -> io::Result<()> {
    let reader = Reader::new(data, VVD_HEADER_BYTES)?;
    if reader.bytes(0, 4)? != b"IDSV" || reader.int(4)? != 4 || reader.int(8)? != checksum {
        return Err(invalid(
            "Rigid animation VVD magic, version or checksum does not match",
        ));
    }
    let count = reader.count(16, MAX_VERTICES)?;
    let start = reader.count(56, data.len())?;
    if count == 0 || start < VVD_HEADER_BYTES {
        return Err(invalid(
            "Rigid animation needs a bounded VVD root vertex stream",
        ));
    }
    reader.bytes(start, count * VVD_VERTEX_BYTES)?;
    for index in 0..count {
        let vertex = start + index * VVD_VERTEX_BYTES;
        if reader.byte(vertex + 15)? != 1
            || reader.byte(vertex + 12)? != 0
            || reader.float(vertex)? != 1.0
        {
            return Err(invalid(
                "Rigid animation vertices need one unit root weight",
            ));
        }
    }
    Ok(())
}
