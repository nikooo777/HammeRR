use std::io;

use glam::{DQuat, Vec4};

use super::{
    LocalPose, MAX_RIGID_ANIMATION_FRAMES, MDL_HEADER_BYTES, Reader, RigidAnimation, SNAP, bones,
    invalid, local_sequences,
    pose_grid::FIXED_ALIGNMENT,
    sequence_label,
    timed::{Frame, LocalClip},
};

const MAX_FADE_SECONDS: f32 = (MAX_RIGID_ANIMATION_FRAMES - 1) as f32;
const REVERSE_START: f32 = 0.999;

#[derive(Debug)]
pub struct TransitionStep {
    pub name: String,
    pub start: f32,
    pub duration: f32,
    pub fade: f32,
    pub reverse: bool,
}

pub(super) struct Link {
    pub(super) base: usize,
    reverse: bool,
}

impl Link {
    pub(super) fn forward(base: usize) -> Self {
        Self {
            base,
            reverse: false,
        }
    }
}

#[derive(Debug)]
pub(super) struct Transition {
    pub(super) steps: Vec<TransitionStep>,
    pub(super) duration: f32,
    source_cycle: f32,
    goal_looping: bool,
}

fn nodes(reader: &Reader<'_>, base: usize) -> io::Result<(usize, usize)> {
    let count = reader.count(248, u8::MAX.into())?;
    Ok((
        reader.count(base + 112, count)?,
        reader.count(base + 116, count)?,
    ))
}

fn next_node(reader: &Reader<'_>, exit: usize, goal: usize) -> io::Result<usize> {
    if exit == goal {
        return Ok(0);
    }
    if exit == 0 || goal == 0 || reader.int(252)? < MDL_HEADER_BYTES as i32 {
        return Err(invalid("Animation needs a valid transition graph"));
    }
    let count = reader.count(248, u8::MAX.into())?;
    let graph = reader.bytes(reader.relative(0, 252)?, count * count)?;
    let next = usize::from(graph[(exit - 1) * count + goal - 1]);
    if next > count || next == exit {
        return Err(invalid(
            "Animation transition graph contains an invalid next node",
        ));
    }
    Ok(next)
}

pub(super) fn validate_start(reader: &Reader<'_>, target: usize) -> io::Result<()> {
    let (entry, exit) = nodes(reader, local_sequences(reader)?.at(0)?)?;
    let (goal, _) = nodes(reader, target)?;
    if entry == 0 || goal == 0 || (entry == exit && next_node(reader, exit, goal)? == 0) {
        return Ok(());
    }
    Err(invalid(
        "Animation preview needs a direct start from the initial model sequence",
    ))
}

pub(super) fn route(reader: &Reader<'_>, source: usize, target: usize) -> io::Result<Vec<Link>> {
    if source == target {
        return Err(invalid("Choose a different sequence for the transition"));
    }
    let sequences = local_sequences(reader)?;
    let (entry, mut exit) = nodes(reader, source)?;
    let (goal, _) = nodes(reader, target)?;
    let mut path = vec![Link::forward(source)];
    if entry != 0 && goal != 0 {
        loop {
            let next = next_node(reader, exit, goal)?;
            if next == 0 {
                break;
            }
            let mut link = None;
            for index in 0..sequences.len {
                let base = sequences.at(index)?;
                let pair = nodes(reader, base)?;
                if pair == (exit, next) {
                    link = Some(Link::forward(base));
                    break;
                }
                if pair == (next, exit) && reader.int(base + 120)? != 0 {
                    link = Some(Link {
                        base,
                        reverse: true,
                    });
                    break;
                }
            }
            let link = link.ok_or_else(|| invalid("Animation transition graph is disconnected"))?;
            if path.iter().any(|prior| prior.base == link.base) {
                return Err(invalid("Animation transition graph contains a cycle"));
            }
            path.push(link);
            exit = next;
        }
    }
    path.push(Link::forward(target));
    Ok(path)
}

impl Transition {
    pub(super) fn new(
        reader: &Reader<'_>,
        path: &[Link],
        clips: &[LocalClip],
        seconds: f64,
    ) -> io::Result<Self> {
        let source_duration = clips[0].duration as f32;
        if !(0.0..=clips[0].duration.max(f64::from(source_duration))).contains(&seconds) {
            return Err(invalid(
                "Transition start time must be inside the source clip",
            ));
        }
        let source_cycle =
            if source_duration == 0.0 || (clips[0].looping && seconds as f32 == source_duration) {
                0.0
            } else {
                seconds as f32 / source_duration
            };
        let (entry, exit) = nodes(reader, path[0].base)?;
        let (goal, _) = nodes(reader, path[path.len() - 1].base)?;
        if entry != 0 && goal != 0 && entry != exit && (clips[0].looping || source_cycle < 0.999) {
            return Err(invalid(
                "Complete the current transition sequence before changing it",
            ));
        }
        let mut steps = Vec::with_capacity(path.len() - 1);
        let mut start = 0.0;
        for index in 1..path.len() {
            let Link { base, reverse } = path[index];
            let name = sequence_label(reader, base)?;
            RigidAnimation::validate_sequence_name(&name)?;
            let fade = if reader.int(base + 12)? & SNAP != 0 {
                0.0
            } else {
                reader
                    .float(path[index - 1].base + 108)?
                    .min(reader.float(base + 104)?)
            };
            if !(0.0..=MAX_FADE_SECONDS).contains(&fade) || (fade > 0.0 && start + fade == start) {
                return Err(invalid(
                    "Animation transition fade exceeds the supported time range",
                ));
            }
            let full = clips[index].duration as f32;
            let duration = if reverse { REVERSE_START * full } else { full };
            if index + 1 < path.len() {
                if duration == 0.0 || clips[index].looping {
                    return Err(invalid(
                        "Intermediate sequences must play once with a positive duration",
                    ));
                }
                if fade > duration {
                    return Err(invalid(
                        "Overlapping animation transition fades are unsupported",
                    ));
                }
            }
            steps.push(TransitionStep {
                name,
                start,
                duration,
                fade,
                reverse,
            });
            start += duration.max(fade);
        }
        Ok(Self {
            steps,
            duration: start,
            source_cycle,
            goal_looping: clips[path.len() - 1].looping,
        })
    }

    pub(super) fn goal_time(&self, seconds: f32) -> io::Result<f32> {
        let goal = &self.steps[self.steps.len() - 1];
        if !(0.0..=self.duration).contains(&seconds) {
            return Err(invalid("Animation time must be finite and inside the clip"));
        }
        if seconds < goal.start + goal.fade {
            return Err(invalid(
                "Wait for the goal sequence to finish fading in before changing it",
            ));
        }
        Ok(goal.elapsed(seconds, self.goal_looping))
    }

    pub(super) fn frame(&self, clips: &[LocalClip], seconds: f32) -> Frame {
        let index = self.steps.partition_point(|step| step.start <= seconds) - 1;
        let step = &self.steps[index];
        let dt = seconds - step.start;
        let cycle = if step.reverse {
            (REVERSE_START - dt / clips[index + 1].duration as f32).max(0.0)
        } else if step.duration == 0.0 {
            0.0
        } else {
            step.elapsed(seconds, clips[index + 1].looping) / step.duration
        };
        let weight = if seconds >= step.start + step.fade {
            0.0
        } else {
            let s = (1.0 - dt / step.fade).clamp(0.0, 1.0);
            (3.0 * s * s - 2.0 * s * s * s).clamp(0.0, 1.0)
        };
        let old = &clips[index];
        let previous = if index == 0 { self.source_cycle } else { 1.0 };
        let other_cycle = if old.duration == 0.0 || (index > 0 && self.steps[index - 1].reverse) {
            0.0
        } else {
            let advanced = previous + dt * (old.duration as f32).recip();
            if old.looping {
                advanced.fract()
            } else {
                advanced.min(0.999)
            }
        };
        Frame {
            primary: index + 1,
            cycle,
            secondary: index,
            other_cycle,
            weight,
        }
    }
}

impl TransitionStep {
    fn elapsed(&self, seconds: f32, looping: bool) -> f32 {
        let end = self.start + self.duration;
        if self.duration == 0.0 || (looping && seconds == end) {
            return 0.0;
        }
        if seconds < end {
            return (seconds - self.start).min(self.duration);
        }
        if looping {
            (seconds - self.start).rem_euclid(self.duration)
        } else {
            self.duration
        }
    }
}

pub(super) fn fade_bone(
    current: &mut LocalPose,
    old: LocalPose,
    weight: f32,
    flags: i32,
) -> io::Result<()> {
    let a = Vec4::from(old.rotation.as_quat());
    let mut b = Vec4::from(current.rotation.as_quat());
    if flags & FIXED_ALIGNMENT == 0 {
        b = bones::align_quaternion(a, b);
    }
    let cosine = (a * b).to_array().into_iter().sum::<f32>();
    if 1.0 + cosine <= 1e-6 {
        return Err(invalid("Transition has opposing fixed-alignment rotations"));
    }
    let t = 1.0 - weight;
    let (left, right) = if 1.0 - cosine > 1e-6 {
        let angle = cosine.acos();
        let sine = angle.sin();
        (((1.0 - t) * angle).sin() / sine, (t * angle).sin() / sine)
    } else {
        (1.0 - t, t)
    };
    let rotation = (a * left + b * right)
        .as_dvec4()
        .try_normalize()
        .ok_or_else(|| invalid("Transition produces a degenerate bone rotation"))?;
    current.rotation = DQuat::from_vec4(rotation);
    current.translation =
        (current.translation.as_vec3() * t + old.translation.as_vec3() * weight).as_dvec3();
    Ok(())
}
