use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::CStr,
    io,
    ops::Range,
};

mod autoplay;
mod parameters;
mod pose_grid;
mod timed;
mod transition;

use glam::{DAffine3, DQuat, DVec3, Vec3};
use parameters::Parameters;
pub use parameters::PoseParameter;
use pose_grid::PoseGrid;
pub use timed::AnimationSampler;
use timed::{LocalClip, Playback};
pub use transition::TransitionStep;

use super::{
    bones, invalid,
    reader::{Reader, Table},
    vvd,
};
use crate::mdl::ModelHeader;

const MDL_HEADER_BYTES: usize = 408;
const SEQUENCE_BYTES: usize = 212;
const ANIMATION_BYTES: usize = 100;
const MOVEMENT_BYTES: usize = 44;
const EVENT_BYTES: usize = 80;
const MAX_SEQUENCES: usize = 256;
const MAX_ANIMATION_NAME_BYTES: usize = 63;
const MAX_ANIMATIONS: usize = 256;
pub const MAX_RIGID_ANIMATION_FRAMES: usize = 4096;
const MAX_RIGID_BONES: usize = 128;
const MAX_RIGID_BONE_FRAMES: usize = 16_384;
const MAX_EVENTS: usize = 32;
const MAX_VERTICES: usize = 16_384;
const MAX_MODEL_COORDINATE: f32 = 65_536.0;
const DELTA: i32 = 0x04;
const AUTOPLAY: i32 = 0x08;
pub(super) const LOOPING: i32 = 0x01;
const SNAP: i32 = 0x02;
const NAMED_EVENT: i32 = 0x400;
const NPC_EVENT_LEFTFOOT: i32 = 2050;
const NPC_EVENT_RIGHTFOOT: i32 = 2051;
const LINEAR_XY: i32 = 0x40 | 0x80;
const RAW_POSITION: u8 = 0x01;
const RAW_ROTATION: u8 = 0x02;
const RAW_ROTATION_64: u8 = 0x20;
const ANIMATED_POSITION: u8 = 0x04;
const ANIMATED_ROTATION: u8 = 0x08;

#[derive(Debug)]
pub struct RigidAnimation {
    bones: Box<[RigidBone]>,
    mesh: super::AnimationMesh,
    pose_parameters: Vec<PoseParameter>,
    duration: f64,
    sampler: Option<AnimationSampler>,
    looping: bool,
}

#[derive(Debug)]
pub struct RigidBone {
    parent: Option<usize>,
    reference: DAffine3,
    start: DAffine3,
    translations: Box<[DVec3]>,
    rotations: Option<Box<[DQuat]>>,
}

#[derive(Debug)]
struct BoneTrack {
    base: Vec3,
    offsets: Box<[Vec3]>,
    rotations: RotationTrack,
}

#[derive(Debug)]
enum RotationTrack {
    Fixed(DQuat),
    Animated(Box<[DQuat]>),
}

impl BoneTrack {
    fn fixed(start: LocalPose, frames: usize) -> Self {
        Self {
            base: start.translation.as_vec3(),
            offsets: vec![Vec3::ZERO; frames].into_boxed_slice(),
            rotations: RotationTrack::Fixed(start.rotation),
        }
    }
}

fn validate_name(name: &str, kind: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > MAX_ANIMATION_NAME_BYTES
        || name != name.trim()
        || name.chars().any(char::is_control)
    {
        return Err(invalid(&format!(
            "Animation needs a literal {kind} name of 1–{MAX_ANIMATION_NAME_BYTES} bytes without surrounding whitespace or control characters",
        )));
    }
    Ok(())
}

impl RigidAnimation {
    pub fn validate_sequence_name(name: &str) -> io::Result<()> {
        validate_name(name, "sequence")
    }

    pub fn sequence_names(mdl: &[u8]) -> io::Result<Vec<String>> {
        let (_, reader) = animation_reader(mdl)?;
        let table = local_sequences(&reader)?;
        let mut seen = BTreeSet::new();
        let mut names = Vec::with_capacity(table.len);
        for index in 0..table.len {
            let base = table.at(index)?;
            let name = sequence_label(&reader, base)?;
            Self::validate_sequence_name(&name)?;
            if !seen.insert(name.to_ascii_lowercase()) {
                return Err(invalid("Rigid animation sequence name is ambiguous"));
            }
            if reader.int(base + 12)? & AUTOPLAY == 0 {
                names.push(name);
            }
        }
        Ok(names)
    }

    pub fn parse(
        mdl: &[u8],
        vvd: &[u8],
        sequence_name: &str,
        values: &BTreeMap<String, f64>,
    ) -> io::Result<Self> {
        Self::decode(mdl, vvd, sequence_name, values, None)
    }

    pub fn transition(
        mdl: &[u8],
        vvd: &[u8],
        from: &str,
        source_seconds: f64,
        to: &str,
    ) -> io::Result<Self> {
        Self::validate_sequence_name(to)?;
        Self::decode(mdl, vvd, from, &BTreeMap::new(), Some((to, source_seconds)))
    }

    fn decode(
        mdl: &[u8],
        vvd: &[u8],
        sequence_name: &str,
        values: &BTreeMap<String, f64>,
        change: Option<(&str, f64)>,
    ) -> io::Result<Self> {
        Self::validate_sequence_name(sequence_name)?;
        let (header, reader) = animation_reader(mdl)?;
        for offset in [164, 260, 268, 276, 284, 320, 336, 352, 384, 400] {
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
        let bones = reader.bones(MAX_RIGID_BONES)?;
        if bones.len == 0 || bones.start < MDL_HEADER_BYTES {
            return Err(invalid("Rigid animation needs a bounded bone table"));
        }
        let parents = (0..bones.len)
            .map(|index| validate_bone(&reader, bones.at(index)?, index))
            .collect::<io::Result<Vec<_>>>()?;
        let reference = bones::reference(&reader)?;
        bones::validate_animation_skinning(&reference.skinning)?;

        let (source, layers) = sequence(&reader, sequence_name)?;
        let path = if let Some((goal, _)) = change {
            let (goal, _) = sequence(&reader, goal)?;
            transition::route(&reader, source, goal)?
        } else {
            transition::validate_start(&reader, source)?;
            vec![transition::Link::forward(source)]
        };
        let animations = reader.table(0, 180, 184, ANIMATION_BYTES, MAX_ANIMATIONS)?;
        let mut parameters = Parameters::new(&reader, values)?;
        let mut available = MAX_RIGID_BONE_FRAMES;
        let mut clips = Vec::with_capacity(path.len());
        let mut playback = None;
        for (index, link) in path.iter().enumerate() {
            let base = link.base;
            let intermediate = index > 0 && index + 1 < path.len();
            let flags = primary_flags(&reader, base, intermediate)?;
            let grid = PoseGrid::read(&reader, &bones, &animations, &mut parameters, base, flags)?;
            let mut append = |sample: &Animation| -> io::Result<()> {
                available = available
                    .checked_sub(sample.frames * bones.len)
                    .ok_or_else(|| invalid("Rigid animation exceeds its total bone frame limit"))?;
                clips.push(LocalClip {
                    tracks: primary_tracks(&reader, &bones, &grid, sample)?,
                    weights: grid.weights.clone(),
                    looping: flags == LOOPING,
                    duration: (sample.frames - 1) as f64 / sample.fps,
                });
                Ok(())
            };
            let first = &grid.samples[grid.primary];
            append(first)?;
            if let Some(weight) = grid.mixed_fraction {
                if change.is_some() {
                    return Err(invalid(
                        "Sequence transitions require exact timed grid keys",
                    ));
                }
                let next = &grid.samples[grid.primary + 1];
                append(next)?;
                // Playback rate uses both unsnapped weights, even when the pose snaps to a key.
                let rate = |clip: &Animation| clip.fps as f32 / (clip.frames - 1) as f32;
                let rate = (1.0 - weight) * rate(first) + weight * rate(next);
                playback = Some(Playback::Grid {
                    weight: pose_grid::snap(weight),
                    duration: rate.recip(),
                });
            }
        }
        if let Some((_, seconds)) = change {
            playback = Some(Playback::Transition(transition::Transition::new(
                &reader, &path, &clips, seconds,
            )?));
        }
        let overlays =
            autoplay::starting_pose(&reader, &bones, &animations, &mut parameters, &layers)?;
        let pose_parameters = if change.is_some() {
            Vec::new()
        } else {
            parameters.finish()?
        };
        let looping = change.is_none() && clips[0].looping;
        let (tracks, sampler, duration) = if let Some(playback) = playback {
            let duration = f64::from(playback.duration());
            let sampler = AnimationSampler::new(
                &reader,
                &bones,
                clips,
                playback,
                &parents,
                &reference.poses,
                &overlays,
            )?;
            (sampler.initial_tracks()?, Some(sampler), duration)
        } else {
            let clip = clips.remove(0);
            (clip.tracks, None, clip.duration)
        };
        let bones = bone_tracks(tracks, &reference.poses, &parents, &overlays)?;
        let mesh = vvd::animation_mesh(vvd, header.checksum, MAX_VERTICES, reference.skinning)?;
        Ok(Self {
            bones,
            mesh,
            pose_parameters,
            duration,
            sampler,
            looping,
        })
    }

    pub fn validate_particle_motion(&self) -> io::Result<()> {
        if self.sampler.is_some() {
            return Err(invalid(
                "Particle motion does not support timed pose blends or sequence transitions",
            ));
        }
        if self.looping
            && self.bones.iter().any(|bone| {
                let last = bone.translations.len() - 1;
                bone.translations[last] != DVec3::ZERO
                    || bone
                        .rotations
                        .as_ref()
                        .is_some_and(|samples| !samples[last].abs_diff_eq(DQuat::IDENTITY, 1e-12))
            })
        {
            return Err(invalid(
                "Rigid animation needs matching first and last loop poses",
            ));
        }
        Ok(())
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    /// When a sampler is present these bones contain only the starting pose.
    pub fn bones(&self) -> &[RigidBone] {
        &self.bones
    }

    pub fn sampler(&self) -> Option<&AnimationSampler> {
        self.sampler.as_ref()
    }

    pub fn transition_steps(&self) -> Option<&[TransitionStep]> {
        Some(&self.sampler()?.transition()?.steps)
    }

    pub fn transition_goal_time(&self, seconds: f32) -> io::Result<f32> {
        self.sampler()
            .and_then(AnimationSampler::transition)
            .ok_or_else(|| invalid("This animation has no sequence transition"))?
            .goal_time(seconds)
    }

    pub fn pose_parameters(&self) -> &[PoseParameter] {
        &self.pose_parameters
    }

    pub fn mesh(&self) -> &super::AnimationMesh {
        &self.mesh
    }
}

fn animation_reader(mdl: &[u8]) -> io::Result<(ModelHeader, Reader<'_>)> {
    let header = ModelHeader::parse(mdl)?;
    let reader = Reader::new(mdl, MDL_HEADER_BYTES)?;
    if reader.int(4)? != 44 || header.is_static_prop() {
        return Err(invalid("Rigid animation needs a non-static version 44 MDL"));
    }
    Ok((header, reader))
}

impl RigidBone {
    pub fn parent(&self) -> Option<usize> {
        self.parent
    }

    pub fn initial_delta(&self) -> DAffine3 {
        self.start * self.reference.inverse()
    }

    pub fn translations(&self) -> &[DVec3] {
        &self.translations
    }

    pub fn initial_position(&self) -> DVec3 {
        self.start.translation
    }

    pub fn rotation_deltas(&self) -> Option<&[DQuat]> {
        self.rotations.as_deref()
    }
}

fn validate_bone(reader: &Reader<'_>, base: usize, index: usize) -> io::Result<Option<usize>> {
    let parent = match reader.int(base + 4)? {
        -1 => None,
        parent if parent >= 0 && (parent as usize) < index => Some(parent as usize),
        _ => return Err(invalid("Rigid animation requires parent-first bone order")),
    };
    if reader.int(base + 160)? & 0x1f != 0
        || reader.int(base + 164)? != 0
        || reader.int(base + 168)? != 0
    {
        return Err(invalid(
            "Rigid animation requires ordinary nonprocedural bones",
        ));
    }
    for offset in (8..32).step_by(4) {
        if reader.int(base + offset)? != -1 {
            return Err(invalid("Rigid animation does not support bone controllers"));
        }
    }
    Ok(parent)
}

fn sequence(reader: &Reader<'_>, name: &str) -> io::Result<(usize, Vec<usize>)> {
    let sequences = local_sequences(reader)?;
    let mut selected = None;
    let mut layers = Vec::new();
    for index in 0..sequences.len {
        let base = sequences.at(index)?;
        let flags = reader.int(base + 12)?;
        if flags & AUTOPLAY != 0 {
            layers.push(base);
        }
        let label = sequence_label(reader, base)?;
        if label.eq_ignore_ascii_case(name) && selected.replace(base).is_some() {
            return Err(invalid("Rigid animation sequence name is ambiguous"));
        }
    }
    let base = selected.ok_or_else(|| invalid("Rigid animation sequence is unavailable"))?;
    Ok((base, layers))
}

fn primary_flags(reader: &Reader<'_>, base: usize, intermediate: bool) -> io::Result<i32> {
    let flags = reader.int(base + 12)?;
    if flags & AUTOPLAY != 0 {
        return Err(invalid("An autoplay layer cannot be the primary sequence"));
    }
    // SNAP clears the previous sequence's fade, leaving the clip's own timing intact.
    let cycle_flags = flags & !SNAP;
    if !matches!(cycle_flags, 0 | LOOPING) {
        return Err(invalid(
            "Primary animation supports only looping and snap sequence flags",
        ));
    }
    validate_sequence(reader, base, intermediate)?;
    Ok(cycle_flags)
}

fn validate_sequence(reader: &Reader<'_>, base: usize, intermediate: bool) -> io::Result<()> {
    if base < MDL_HEADER_BYTES
        || reader.relative(base, 0)? != 0
        || reader.int(base + 60)? < SEQUENCE_BYTES as i32
        || reader.int(base + 156)? < SEQUENCE_BYTES as i32
    {
        return Err(invalid(
            "Invalid sequence header, animation grid or bone weights",
        ));
    }
    match reader.int(base + 120)? {
        0 => {}
        1 if intermediate => {}
        1 => {
            return Err(invalid(
                "Bidirectional sequences are supported only as intermediate links",
            ));
        }
        _ => return Err(invalid("Unsupported animation transition node flags")),
    }
    for offset in [64, 100, 136, 140, 144, 148, 164, 180, 184] {
        if reader.int(base + offset)? != 0 {
            return Err(invalid(
                "Rigid animation does not support sequence movement, IK or nested layers",
            ));
        }
    }
    Ok(())
}

fn local_sequences(reader: &Reader<'_>) -> io::Result<Table> {
    let table = reader.table(0, 188, 192, SEQUENCE_BYTES, MAX_SEQUENCES)?;
    if table.len > 0 && table.start < MDL_HEADER_BYTES {
        return Err(invalid(
            "Local animation sequence table overlaps the MDL header",
        ));
    }
    Ok(table)
}

fn sequence_label(reader: &Reader<'_>, base: usize) -> io::Result<String> {
    reader.string(reader.relative(base, 4)?)
}

fn validate_events(reader: &Reader<'_>, sequence: usize, timed_grid: bool) -> io::Result<()> {
    let events = reader.table(sequence, 24, 28, EVENT_BYTES, MAX_EVENTS)?;
    for index in 0..events.len {
        let event = events.at(index)?;
        let options = CStr::from_bytes_until_nul(reader.bytes(event + 12, 64)?)
            .map_err(|_| invalid("Rigid animation event options need a terminator"))?;
        if !(0.0..=1.0).contains(&reader.float(event)?) {
            return Err(invalid("Animation event cycle must be in 0–1"));
        }
        let id = reader.int(event + 4)?;
        let kind = reader.int(event + 8)?;
        let name = reader.int(event + 76)?;
        if timed_grid
            && matches!(id, NPC_EVENT_LEFTFOOT | NPC_EVENT_RIGHTFOOT)
            && kind == 0
            && name == 0
            && options.to_bytes().is_empty()
        {
            continue;
        }
        if id != 0 || kind != NAMED_EVENT || name <= 0 {
            return Err(invalid(
                "Rigid animation needs supported pose-neutral events",
            ));
        }
        match reader.string(reader.relative(event, 76)?)?.as_str() {
            "AE_CL_PLAYSOUND" | "AE_CL_STOPSOUND" => {}
            "AE_THUMPER_THUMP" if options.to_bytes().is_empty() => {}
            _ => {
                return Err(invalid(
                    "Rigid animation contains an unsupported animation event",
                ));
            }
        }
    }
    Ok(())
}

struct Animation {
    fps: f64,
    frames: usize,
    stream: Range<usize>,
}

fn animation_info(
    reader: &Reader<'_>,
    base: usize,
    flags: i32,
    grid_len: usize,
) -> io::Result<Animation> {
    let fps = reader.float(base + 8)?;
    let frames = reader.count(base + 16, MAX_RIGID_ANIMATION_FRAMES)?;
    if base < MDL_HEADER_BYTES
        || reader.relative(base, 0)? != 0
        || reader.int(base + 12)? != flags
        || frames == 0
        || !(1.0..=240.0).contains(&fps)
        || reader.int(base + 56)? < ANIMATION_BYTES as i32
    {
        return Err(invalid(
            "Rigid animation needs a bounded embedded frame stream",
        ));
    }
    for offset in [52, 60, 64, 68, 72, 76, 80, 84, 88, 92] {
        if reader.int(base + offset)? != 0 {
            return Err(invalid(
                "Rigid animation does not support sections, external data or IK",
            ));
        }
    }
    let start = reader.relative(base, 56)?;
    if frames > 1 {
        reader.bytes(start, 4)?;
    }
    let limit = match reader.int(base + 20)? {
        0 => usize::MAX,
        1 if grid_len > 1 && flags == LOOPING && frames > 1 => {
            let movement = reader.relative(base, 24)?;
            if movement < start + 4 {
                return Err(invalid("Animation movement overlaps the frame stream"));
            }
            validate_xy_movement(reader, movement, frames)?;
            movement
        }
        _ => return Err(invalid("Unsupported animation movement table")),
    };
    Ok(Animation {
        fps: f64::from(fps),
        frames,
        stream: start..limit,
    })
}

fn validate_xy_movement(reader: &Reader<'_>, movement: usize, frames: usize) -> io::Result<()> {
    reader.bytes(movement, MOVEMENT_BYTES)?;
    let speed = reader.float(movement + 8)?;
    let direction = Vec3::from_array(reader.vector(movement + 20)?);
    let position = Vec3::from_array(reader.vector(movement + 32)?);
    if reader.int(movement)? != (frames - 1) as i32
        || reader.int(movement + 4)? != LINEAR_XY
        || speed <= 0.0
        || speed > MAX_MODEL_COORDINATE
        || reader.float(movement + 12)? != speed
        || reader.float(movement + 16)? != 0.0
        || direction.z != 0.0
        || !direction.is_normalized()
        || position.z != 0.0
        || position.abs().max_element() > MAX_MODEL_COORDINATE
    {
        return Err(invalid(
            "Looping pose grids require bounded, constant XY movement over the whole clip",
        ));
    }
    Ok(())
}

fn track_ranges(
    reader: &Reader<'_>,
    animation: &Animation,
    count: usize,
) -> io::Result<Vec<Option<Range<usize>>>> {
    let mut tracks = vec![None; count];
    let mut previous = None;
    let mut track = animation.stream.start;
    loop {
        if track + 4 > animation.stream.end {
            return Err(invalid("Animation track overlaps its movement table"));
        }
        let index = usize::from(reader.byte(track)?);
        let next = reader.short(track + 2)? as i16;
        if index >= count
            || previous.is_some_and(|previous| index <= previous)
            || (next != 0 && (next < 4 || index + 1 == count))
        {
            return Err(invalid(
                "Rigid animation needs ordered embedded tracks with valid bone indices and offsets",
            ));
        }
        let limit = if next == 0 {
            animation.stream.end
        } else {
            track + next as usize
        };
        tracks[index] = Some(track..limit);
        if next == 0 {
            break;
        }
        previous = Some(index);
        track = limit;
    }
    Ok(tracks)
}

fn primary_tracks(
    reader: &Reader<'_>,
    bones: &Table,
    grid: &PoseGrid,
    sample: &Animation,
) -> io::Result<Vec<BoneTrack>> {
    let mut defaults = Vec::with_capacity(bones.len);
    for index in 0..bones.len {
        let (rotation, translation) = bones::local_pose(reader, bones.at(index)?)?;
        defaults.push(LocalPose {
            rotation,
            translation,
        });
    }
    if grid.samples.len() == 1 || sample.frames > 1 {
        let ranges = track_ranges(reader, sample, bones.len)?;
        return defaults
            .into_iter()
            .zip(ranges)
            .enumerate()
            .map(|(index, (pose, track))| match track {
                Some(track) if grid.weights[index] > 0.0 => bone_track(
                    reader,
                    bones.at(index)?,
                    track.start,
                    track.end,
                    sample.frames,
                    pose,
                ),
                _ => Ok(BoneTrack::fixed(pose, sample.frames)),
            })
            .collect();
    }
    let poses = grid.fixed_pose(reader, bones, &defaults)?;
    Ok(poses
        .into_iter()
        .map(|pose| BoneTrack::fixed(pose, 1))
        .collect())
}

fn bone_tracks(
    tracks: Vec<BoneTrack>,
    reference: &[DAffine3],
    parents: &[Option<usize>],
    overlays: &[DAffine3],
) -> io::Result<Box<[RigidBone]>> {
    let mut decoded = Vec::<RigidBone>::with_capacity(tracks.len());
    for (index, ((&reference, &parent), track)) in
        reference.iter().zip(parents).zip(tracks).enumerate()
    {
        let parent_index = parent;
        let parent = parent.map(|index| &decoded[index]);
        let (rotation, mut rotations) = track.rotations.into_deltas();
        let translation = (track.base + track.offsets[0]).as_dvec3();
        let mut translations: Box<[DVec3]> = track
            .offsets
            .iter()
            .map(|offset| (track.base + *offset).as_dvec3() - translation)
            .collect();
        // A constant POST rotation cancels from the bone's rotation relative to frame zero.
        let mut start = LocalPose {
            rotation,
            translation,
        }
        .with_post(overlays[index]);
        if let Some(parent) = parent {
            start = parent.start * start;
            for offset in &mut translations {
                *offset = parent.start.transform_vector3(*offset);
            }
            if let Some(samples) = &mut rotations {
                let basis = DQuat::from_mat3(&parent.start.matrix3).normalize();
                for sample in &mut samples[1..] {
                    *sample = (basis * *sample * basis.conjugate()).normalize();
                }
            }
        }
        if !start.is_finite()
            || translations.iter().any(|offset| {
                !offset.is_finite()
                    || (start.translation + *offset).abs().max_element()
                        > f64::from(MAX_MODEL_COORDINATE)
            })
        {
            return Err(invalid(
                "Rigid animation bone positions exceed model coordinates",
            ));
        }
        decoded.push(RigidBone {
            parent: parent_index,
            reference,
            start,
            translations,
            rotations,
        });
    }
    Ok(decoded.into_boxed_slice())
}

fn packed_rotation(reader: &Reader<'_>, start: usize, wide: bool) -> io::Result<DQuat> {
    let (x, y, z, negative) = if wide {
        let packed = u64::from_le_bytes(reader.bytes(start, 8)?.try_into().unwrap());
        let component = |shift: u32| {
            let value = ((packed >> shift) & 0x1f_ffff) as i32;
            (value - 0x10_0000) as f32 * (1.0 / 1_048_576.5)
        };
        (
            component(0),
            component(21),
            component(42),
            packed >> 63 != 0,
        )
    } else {
        let x = reader.short(start)?;
        let y = reader.short(start + 2)?;
        let z = reader.short(start + 4)?;
        (
            (f32::from(x) - 32768.0) / 32768.0,
            (f32::from(y) - 32768.0) / 32768.0,
            (f32::from(z & 0x7fff) - 16384.0) / 16384.0,
            z & 0x8000 != 0,
        )
    };
    let w = (1.0 - x * x - y * y - z * z).sqrt();
    if !w.is_finite() {
        return Err(invalid(
            "MDL packed bone rotation is outside the unit sphere",
        ));
    }
    Ok(
        glam::Quat::from_xyzw(x, y, z, if negative { -w } else { w })
            .as_dquat()
            .normalize(),
    )
}

#[derive(Clone, Copy)]
struct LocalPose {
    rotation: DQuat,
    translation: DVec3,
}

impl LocalPose {
    const IDENTITY: Self = Self {
        rotation: DQuat::IDENTITY,
        translation: DVec3::ZERO,
    };

    fn with_post(self, overlay: DAffine3) -> DAffine3 {
        let mut pose = DAffine3::from_rotation_translation(self.rotation, self.translation);
        pose.matrix3 *= overlay.matrix3;
        pose.translation += overlay.translation;
        pose
    }
}

fn packed_pose(
    reader: &Reader<'_>,
    start: usize,
    limit: usize,
    flags: u8,
    mut pose: LocalPose,
) -> io::Result<LocalPose> {
    let rotation_bytes = match flags & (RAW_ROTATION | RAW_ROTATION_64) {
        0 => 0,
        RAW_ROTATION => 6,
        RAW_ROTATION_64 => 8,
        _ => return Err(invalid("MDL bone has two packed rotation formats")),
    };
    let has_position = flags & RAW_POSITION != 0;
    if start + rotation_bytes + usize::from(has_position) * 6 > limit {
        return Err(invalid("Packed MDL pose overlaps the next bone track"));
    }
    if rotation_bytes != 0 {
        pose.rotation = packed_rotation(reader, start, rotation_bytes == 8)?;
    }
    if has_position {
        for axis in 0..3 {
            let bits = reader.short(start + rotation_bytes + axis * 2)?;
            pose.translation[axis] = half::f16::from_bits(bits).to_f64();
        }
        if !pose.translation.is_finite() {
            return Err(invalid("MDL packed bone position is not finite"));
        }
    }
    Ok(pose)
}

fn bone_track(
    reader: &Reader<'_>,
    bone: usize,
    start: usize,
    limit: usize,
    frames: usize,
    reference_local: LocalPose,
) -> io::Result<BoneTrack> {
    let flags = reader.byte(start + 1)?;
    if flags & !(RAW_POSITION | RAW_ROTATION | RAW_ROTATION_64) == 0 {
        let pose = packed_pose(reader, start + 4, limit, flags, reference_local)?;
        return Ok(BoneTrack::fixed(pose, frames));
    }
    if flags & !(ANIMATED_POSITION | ANIMATED_ROTATION) != 0 {
        return Err(invalid(
            "Unsupported MDL bone track flags or mixed packed and animated channels",
        ));
    }
    let rotation_start = start + 4;
    let has_rotation = flags & ANIMATED_ROTATION != 0;
    let has_position = flags & ANIMATED_POSITION != 0;
    let position_start = rotation_start + usize::from(has_rotation) * 6;
    let data_start = position_start + usize::from(has_position) * 6;
    if data_start > limit {
        return Err(invalid("Rigid animation track headers overlap"));
    }
    let base = Vec3::from_array(reader.vector(bone + 32)?);
    let mut offsets = vec![Vec3::ZERO; frames];
    if has_position {
        decode_channels(
            reader,
            position_start,
            data_start..limit,
            reader.vector(bone + 72)?,
            &mut offsets,
        )?;
    }
    let first = base + offsets[0];
    if offsets.iter().any(|offset| {
        let position = base + *offset;
        !position.is_finite()
            || position.abs().max_element() > MAX_MODEL_COORDINATE
            || (position - first).abs().max_element() > MAX_MODEL_COORDINATE
    }) {
        return Err(invalid(
            "Rigid animation needs finite, bounded bone translations",
        ));
    }
    let rotations = if has_rotation {
        let mut angles = vec![Vec3::from_array(reader.vector(bone + 60)?); frames];
        decode_channels(
            reader,
            rotation_start,
            data_start..limit,
            reader.vector(bone + 84)?,
            &mut angles,
        )?;
        rotation_track(&angles)?
    } else {
        RotationTrack::Fixed(reference_local.rotation)
    };
    Ok(BoneTrack {
        base,
        offsets: offsets.into_boxed_slice(),
        rotations,
    })
}

impl RotationTrack {
    fn into_deltas(self) -> (DQuat, Option<Box<[DQuat]>>) {
        let mut samples = match self {
            Self::Fixed(rotation) => return (rotation, None),
            Self::Animated(samples) => samples,
        };
        let first = samples[0];
        if samples[1..].iter().all(|&value| value == first) {
            return (first, None);
        }
        let inverse = first.normalize().conjugate();
        samples[0] = DQuat::IDENTITY;
        for value in &mut samples[1..] {
            *value = (*value * inverse).normalize();
        }
        (first, Some(samples))
    }
}

fn rotation_track(angles: &[Vec3]) -> io::Result<RotationTrack> {
    let first = angles[0];
    if !first.is_finite() {
        return Err(invalid(
            "Rigid animation requires finite local bone rotations",
        ));
    }
    if angles[1..].iter().all(|angle| *angle == first) {
        return Ok(RotationTrack::Animated(
            vec![studio_rotation(first); angles.len()].into_boxed_slice(),
        ));
    }
    if angles
        .iter()
        .any(|angle| !angle.is_finite() || angle.abs().max_element() > std::f32::consts::TAU)
    {
        return Err(invalid(
            "Rigid animation needs bounded angles for changing rotations",
        ));
    }
    let samples: Box<[_]> = angles.iter().copied().map(studio_rotation).collect();
    if samples
        .windows(2)
        .any(|pair| pair[0].dot(pair[1]).abs() < 0.001)
    {
        return Err(invalid(
            "Rigid animation needs unambiguous adjacent quaternion alignment",
        ));
    }
    Ok(RotationTrack::Animated(samples))
}

fn studio_rotation(angle: Vec3) -> DQuat {
    DQuat::from_rotation_z(f64::from(angle.z))
        * DQuat::from_rotation_y(f64::from(angle.y))
        * DQuat::from_rotation_x(f64::from(angle.x))
}

fn decode_channels(
    reader: &Reader<'_>,
    pointers: usize,
    range: std::ops::Range<usize>,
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
            .filter(|head| offset > 0 && range.contains(head))
            .ok_or_else(|| invalid("Rigid animation channel offset is out of range"))?;
        if frames.len() > 1 && reader.byte(head + 1)? == 1 {
            return Err(invalid(
                "Rigid animation does not support a one-sample first channel run",
            ));
        }
        let mut remaining = &mut *frames;
        while !remaining.is_empty() {
            let valid = usize::from(reader.byte(head)?);
            let count = usize::from(reader.byte(head + 1)?);
            let end = head + (valid + 1) * 2;
            if valid == 0 || valid > count || count > remaining.len() || end > range.end {
                return Err(invalid("Rigid animation channel run is out of range"));
            }
            reader.bytes(head + 2, valid * 2)?;
            let (run, tail) = remaining.split_at_mut(count);
            for (index, frame) in run.iter_mut().enumerate() {
                let value = reader.short(head + 2 + index.min(valid - 1) * 2)? as i16;
                frame[axis] += f32::from(value) * scale;
            }
            remaining = tail;
            head = end;
        }
    }
    Ok(())
}
