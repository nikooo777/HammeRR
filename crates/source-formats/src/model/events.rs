use std::{collections::BTreeSet, ffi::CStr, io};

use super::{
    invalid,
    reader::{Reader, Table},
};

pub(super) const SEQUENCE_BYTES: usize = 212;
pub(super) const MAX_LOCAL_SEQUENCES: usize = 4096;
pub(super) const NAMED_EVENT: i32 = 0x400;
const MAX_MODEL_EVENTS: usize = 4096;

pub(super) struct Event<'a> {
    pub id: i32,
    pub kind: i32,
    pub name: Option<String>,
    pub options: &'a str,
}

impl<'a> Reader<'a> {
    pub(super) fn sequences(&self, limit: usize) -> io::Result<Table> {
        self.table(0, 188, 192, SEQUENCE_BYTES, limit)
    }

    pub(super) fn events(&self, sequence: usize, limit: usize) -> io::Result<Table> {
        self.table(sequence, 24, 28, 80, limit)
    }

    pub(super) fn event(&self, start: usize) -> io::Result<Event<'a>> {
        let options = CStr::from_bytes_until_nul(self.bytes(start + 12, 64)?)
            .map_err(|_| invalid("Animation event options need a terminator"))?
            .to_str()
            .map_err(|_| invalid("Animation event options must be UTF-8"))?;
        let kind = self.int(start + 8)?;
        let name = match self.int(start + 76)? {
            0 if kind & NAMED_EVENT == 0 => None,
            offset if offset > 0 && kind & NAMED_EVENT != 0 => {
                Some(self.string(self.relative(start, 76)?)?)
            }
            _ => return Err(invalid("Invalid animation event name offset")),
        };
        Ok(Event {
            id: self.int(start + 4)?,
            kind,
            name,
            options,
        })
    }
}

#[derive(Default)]
pub struct AnimationResources {
    pub sounds: BTreeSet<String>,
    pub particles: BTreeSet<String>,
}

impl AnimationResources {
    fn collect(&mut self, event: Event<'_>) -> io::Result<()> {
        let options = event.options;
        match event
            .name
            .as_deref()
            .map(str::to_ascii_uppercase)
            .as_deref()
        {
            Some(
                "AE_CL_PLAYSOUND"
                | "AE_SV_PLAYSOUND"
                | "AE_CL_EXCLUDE_PLAYER_SOUND"
                | "AE_SV_EXCLUDE_PLAYER_SOUND",
            ) => {}
            Some("AE_CL_CREATE_PARTICLE_EFFECT") => {
                let mut fields = options.split_ascii_whitespace();
                let (Some(effect), Some(_)) = (fields.next(), fields.next()) else {
                    return Err(invalid(
                        "Particle event needs an effect and attachment type",
                    ));
                };
                self.particles.insert(effect.to_owned());
                return Ok(());
            }
            Some(
                "AE_CL_STOPSOUND"
                | "AE_CL_REMOVE_PARTICLE_EFFECT"
                | "AE_EMPTY"
                | "AE_AMMOCRATE_PICKUP_AMMO",
            ) => return Ok(()),
            Some(name) => return Err(invalid(&format!("Unsupported animation event {name}"))),
            None => match event.id {
                1004 | 1008 | 5004 => {}
                6004 | 6005 => {
                    let prefix = if options.is_empty() {
                        "NPC_CombineS"
                    } else {
                        options
                    };
                    for suffix in [
                        "RunFootstepLeft",
                        "RunFootstepRight",
                        "FootstepLeft",
                        "FootstepRight",
                    ] {
                        self.sounds.insert(format!("{prefix}.{suffix}"));
                    }
                    return Ok(());
                }
                1 if options.is_empty() => return Ok(()), // AE_DOOR_OPEN
                id => return Err(invalid(&format!("Unsupported legacy animation event {id}"))),
            },
        }
        if options.trim().is_empty() {
            return Err(invalid("Animation sound event needs a file or cue"));
        }
        self.sounds.insert(options.to_owned());
        Ok(())
    }
}

pub fn animation_resources(mdl: &[u8]) -> io::Result<AnimationResources> {
    let reader = Reader::new(mdl, 408)?;
    let sequences = reader.sequences(MAX_LOCAL_SEQUENCES)?;
    let mut remaining = MAX_MODEL_EVENTS;
    let mut resources = AnimationResources::default();
    for sequence in 0..sequences.len {
        let events = reader
            .events(sequences.at(sequence)?, remaining)
            .map_err(|e| invalid(&format!("Sequence {sequence} event table: {e}")))?;
        remaining -= events.len;
        for index in 0..events.len {
            reader
                .event(events.at(index)?)
                .and_then(|event| resources.collect(event))
                .map_err(|e| invalid(&format!("Sequence {sequence} event {index}: {e}")))?;
        }
    }
    Ok(resources)
}
