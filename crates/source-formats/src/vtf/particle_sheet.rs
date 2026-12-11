use std::ops::Range;

use super::{
    Error, ImageFormat, RESOURCE_ENTRY_BYTES, RESOURCE_HIGH_RES, ResourceEntry, Vtf, f32_at,
    resource_entries, u32_at,
};

const RESOURCE_SHEET: [u8; 3] = [0x10, 0, 0];
const RESOURCE_THUMBNAIL: [u8; 3] = [1, 0, 0];
const RESOURCE_INLINE: u8 = 0x02;
const MAX_RESOURCES: usize = 32;
const MAX_SEQUENCES: u32 = 64;
const MAX_FRAMES: usize = 1024;
const MAX_PREVIEW_FRAMES: usize = 18;
const RECT_BYTES: usize = 4 * size_of::<f32>();
const FRAME_BYTES: usize = size_of::<f32>() + 4 * RECT_BYTES;
pub const PARTICLE_SHEET_SAMPLE_COUNT: u16 = 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleSheet {
    frames: [[f32; 4]; MAX_PREVIEW_FRAMES],
    length: u8,
    looping: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleAnimatedAtlas {
    sequences: Vec<(u8, ParticleSheet)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticleStaticAtlas {
    frames: Box<[[f32; 4]; MAX_SEQUENCES as usize]>,
    present: u64,
}

/// Two atlas rectangles in left, top, right, bottom order and the weight of the second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetFramePair {
    pub first: [f32; 4],
    pub second: [f32; 4],
    pub blend: f32,
}

impl ParticleSheet {
    pub fn frame_count(&self) -> u8 {
        self.length
    }

    pub fn frame_pair(&self, index: u16) -> SheetFramePair {
        self.frame_pair_at(u32::from(index))
    }

    pub fn frame_pair_at(&self, index: u32) -> SheetFramePair {
        let length = usize::from(self.length);
        if length == 1 {
            return SheetFramePair {
                first: self.frames[0],
                second: self.frames[0],
                blend: 1.0,
            };
        }
        let sample_count = u32::from(PARTICLE_SHEET_SAMPLE_COUNT);
        let sample = if self.looping {
            index % sample_count
        } else {
            index.min(sample_count - 1)
        } as f32;
        let scale = sample_count as f32 / f32::from(self.length);
        let (first, second, blend) = match (0..length).find(|&frame| frame as f32 * scale >= sample)
        {
            Some(0) if self.looping => (length - 1, 0, 1.0),
            Some(0) => (0, 0, 1.0),
            Some(second) => {
                let first = second - 1;
                let start = first as f32 * scale;
                let end = second as f32 * scale;
                (first, second, (sample - start) / (end - start))
            }
            None if self.looping => {
                let last = length - 1;
                let start = last as f32 * scale;
                (last, 0, (sample - start) / (sample_count as f32 - start))
            }
            None => (length - 1, length - 1, 1.0),
        };
        SheetFramePair {
            first: self.frames[first],
            second: self.frames[second],
            blend,
        }
    }

    fn parse(data: &[u8], sequences: &[u8], length: u8) -> Result<Self, Error> {
        let mut frames = [[0.0; 4]; MAX_PREVIEW_FRAMES];
        let mut shared_records = None;
        parse_sequences(
            data,
            sequences,
            Some(length),
            false,
            |_, records, selected| {
                if shared_records.is_some_and(|shared| shared != records) {
                    return Err(Error::UnsupportedParticleSheet(
                        "requested sequences have different frame data",
                    ));
                }
                if shared_records.is_none() {
                    frames = selected.frames;
                    shared_records = Some(records);
                }
                Ok(())
            },
        )?;
        Ok(Self {
            frames,
            length,
            looping: false,
        })
    }
}

impl ParticleStaticAtlas {
    pub fn frame_pair(&self, sequence: u8) -> Option<SheetFramePair> {
        if u32::from(sequence) >= MAX_SEQUENCES || self.present & (1 << sequence) == 0 {
            return None;
        }
        let rect = self.frames[usize::from(sequence)];
        Some(SheetFramePair {
            first: rect,
            second: rect,
            blend: 1.0,
        })
    }

    pub fn retained_bytes(&self) -> usize {
        size_of_val(self.frames.as_ref())
    }

    fn parse(data: &[u8], sequences: &[u8]) -> Result<Self, Error> {
        let mut frames = Box::new([[0.0; 4]; MAX_SEQUENCES as usize]);
        let present = parse_sequences(data, sequences, Some(1), false, |sequence, _, selected| {
            frames[sequence as usize] = selected.frames[0];
            Ok(())
        })?;
        Ok(Self { frames, present })
    }
}

impl ParticleAnimatedAtlas {
    pub fn sequence(&self, sequence: u8) -> Option<&ParticleSheet> {
        self.sequences
            .binary_search_by_key(&sequence, |&(id, _)| id)
            .ok()
            .map(|index| &self.sequences[index].1)
    }

    pub fn retained_bytes(&self) -> usize {
        self.sequences.capacity() * size_of::<(u8, ParticleSheet)>()
    }

    fn parse(
        data: &[u8],
        sequences: &[u8],
        frame_count: Option<u8>,
        looping: bool,
    ) -> Result<Self, Error> {
        let mut selected_sequences =
            Vec::with_capacity(sequences.len().min(MAX_SEQUENCES as usize));
        parse_sequences(
            data,
            sequences,
            frame_count,
            looping,
            |sequence, _, selected| {
                selected_sequences.push((sequence as u8, selected));
                Ok(())
            },
        )?;
        selected_sequences.sort_unstable_by_key(|&(id, _)| id);
        Ok(Self {
            sequences: selected_sequences,
        })
    }
}

fn parse_sequences<'a>(
    mut data: &'a [u8],
    sequences: &[u8],
    length: Option<u8>,
    looping: bool,
    mut record_sequence: impl FnMut(u32, &'a [u8], ParticleSheet) -> Result<(), Error>,
) -> Result<u64, Error> {
    if sequences.is_empty()
        || length.is_some_and(|value| !(1..=MAX_PREVIEW_FRAMES).contains(&usize::from(value)))
    {
        return Err(Error::UnsupportedParticleSheet(
            "invalid requested sequence layout",
        ));
    }
    let mut requested = 0u64;
    for &sequence in sequences {
        if u32::from(sequence) >= MAX_SEQUENCES || requested & (1 << sequence) != 0 {
            return Err(Error::UnsupportedParticleSheet(
                "invalid requested sequence number",
            ));
        }
        requested |= 1 << sequence;
    }
    let header = take(&mut data, 8)?;
    let version = u32_at(header, 0)?;
    if version != 1 {
        return Err(Error::UnsupportedParticleSheetVersion(version));
    }
    let count = u32_at(header, 4)?;
    if !(1..=MAX_SEQUENCES).contains(&count) {
        return Err(Error::InvalidParticleSheet("sequence count must be 1–64"));
    }

    let mut seen = 0u64;
    for _ in 0..count {
        let record = take(&mut data, 16)?;
        let sequence = u32_at(record, 0)?;
        if sequence >= MAX_SEQUENCES || seen & (1 << sequence) != 0 {
            return Err(Error::InvalidParticleSheet(
                "duplicate or out-of-range sequence number",
            ));
        }
        seen |= 1 << sequence;
        let selected = requested & (1 << sequence) != 0;
        let clamp = u32_at(record, 4)?;
        if clamp > 1 {
            return Err(Error::UnsupportedParticleSheet("unsupported clamp flag"));
        }
        let count = u32_at(record, 8)? as usize;
        if !(1..=MAX_FRAMES).contains(&count) {
            return Err(Error::InvalidParticleSheet("frame count must be 1–1024"));
        }
        let span = f32_at(record, 12)?;
        if !span.is_finite() || span <= 0.0 {
            return Err(Error::InvalidParticleSheet(
                "sequence duration must be finite and positive",
            ));
        }
        if selected && clamp != u32::from(!looping) {
            return Err(Error::UnsupportedParticleSheet(if looping {
                "requested sequences must loop"
            } else {
                "requested sequences must clamp"
            }));
        }
        if selected
            && (count > MAX_PREVIEW_FRAMES || length.is_some_and(|n| count != usize::from(n)))
        {
            return Err(Error::UnsupportedParticleSheet(
                "requested sequences exceed the preview frame count or disagree with the requested count",
            ));
        }

        let mut duration = 0.0;
        let records = take(&mut data, count * FRAME_BYTES)?;
        let mut frames = [[0.0; 4]; MAX_PREVIEW_FRAMES];
        let (frames_in_sequence, _) = records.as_chunks::<FRAME_BYTES>();
        for (index, frame) in frames_in_sequence.iter().enumerate() {
            let dwell = f32_at(frame, 0)?;
            if !dwell.is_finite() || dwell <= 0.0 {
                return Err(Error::InvalidParticleSheet(
                    "frame duration must be finite and positive",
                ));
            }
            duration += dwell;
            let (channels, _) = frame[size_of::<f32>()..].as_chunks::<RECT_BYTES>();
            let rect = coordinates(&channels[0])?;
            for channel in &channels[1..] {
                let channel_rect = coordinates(channel)?;
                if selected && channel_rect != rect {
                    return Err(Error::UnsupportedParticleSheet(
                        "requested sequences must have matching texture coordinates in all four channels",
                    ));
                }
            }
            if selected && dwell != 1.0 {
                return Err(Error::UnsupportedParticleSheet(
                    "requested sequences must have unit frame durations",
                ));
            }
            if selected {
                frames[index] = rect;
            }
        }
        if duration != span {
            return Err(Error::InvalidParticleSheet(
                "sequence duration disagrees with frame durations",
            ));
        }
        if selected {
            record_sequence(
                sequence,
                records,
                ParticleSheet {
                    frames,
                    length: count as u8,
                    looping,
                },
            )?;
        }
    }
    if !data.is_empty() {
        return Err(Error::InvalidParticleSheet(
            "unexpected bytes after sequences",
        ));
    }
    if seen & requested != requested {
        return Err(Error::UnsupportedParticleSheet(
            "missing requested sequence",
        ));
    }
    Ok(requested)
}

impl Vtf {
    pub fn has_particle_sheet(&self) -> bool {
        resource_entries(&self.data[self.resource_directory.clone()])
            .any(|entry| entry.tag == RESOURCE_SHEET)
    }

    pub fn particle_sheet(
        &self,
        sequences: &[u8],
        frame_count: u8,
    ) -> Result<Option<ParticleSheet>, Error> {
        self.particle_sheet_payload()?
            .map(|payload| ParticleSheet::parse(payload, sequences, frame_count))
            .transpose()
    }

    pub fn particle_animated_atlas(
        &self,
        sequences: &[u8],
    ) -> Result<Option<ParticleAnimatedAtlas>, Error> {
        self.particle_sheet_payload()?
            .map(|payload| ParticleAnimatedAtlas::parse(payload, sequences, None, false))
            .transpose()
    }

    pub fn particle_looping_atlas(
        &self,
        sequences: &[u8],
        frame_count: u8,
    ) -> Result<Option<ParticleAnimatedAtlas>, Error> {
        self.particle_sheet_payload()?
            .map(|payload| {
                ParticleAnimatedAtlas::parse(payload, sequences, Some(frame_count), true)
            })
            .transpose()
    }

    pub fn particle_static_atlas(
        &self,
        sequences: &[u8],
    ) -> Result<Option<ParticleStaticAtlas>, Error> {
        self.particle_sheet_payload()?
            .map(|payload| ParticleStaticAtlas::parse(payload, sequences))
            .transpose()
    }

    fn particle_sheet_payload(&self) -> Result<Option<&[u8]>, Error> {
        if !self.has_particle_sheet() {
            return Ok(None);
        }

        let directory = &self.data[self.resource_directory.clone()];
        if directory.len() / RESOURCE_ENTRY_BYTES > MAX_RESOURCES {
            return Err(Error::InvalidHeader(
                "resource count exceeds the native limit",
            ));
        }
        let header_size = u32_at(&self.data, 12)? as usize;
        let mut tags = [[0; 3]; MAX_RESOURCES];
        let mut chunks = [const { 0..0 }; MAX_RESOURCES];
        let mut payload = None;
        for (index, entry) in resource_entries(directory).enumerate() {
            if tags[..index].contains(&entry.tag) {
                return Err(Error::InvalidHeader("duplicate resource tag"));
            }
            tags[index] = entry.tag;
            let offset = entry.value as usize;
            match entry.flags {
                0 => {}
                RESOURCE_INLINE
                    if !matches!(
                        entry.tag,
                        RESOURCE_SHEET | RESOURCE_HIGH_RES | RESOURCE_THUMBNAIL
                    ) =>
                {
                    continue;
                }
                _ => return Err(Error::InvalidHeader("invalid resource flags")),
            }
            if offset < header_size {
                return Err(Error::InvalidHeader(
                    "resource offset lies inside the header",
                ));
            }
            let data = self.resource_payload(&entry)?;
            if chunks[..index]
                .iter()
                .any(|chunk| chunk.start < data.end && offset < chunk.end)
            {
                return Err(Error::InvalidHeader("resource chunks overlap"));
            }
            chunks[index] = offset..data.end;
            if entry.tag == RESOURCE_SHEET {
                payload = Some(data);
            }
        }
        Ok(payload.map(|range| &self.data[range]))
    }

    fn resource_payload(&self, entry: &ResourceEntry) -> Result<Range<usize>, Error> {
        let offset = entry.value as usize;
        let (start, length) = match entry.tag {
            RESOURCE_HIGH_RES => return Ok(self.high_res.clone()),
            RESOURCE_THUMBNAIL => {
                let format = ImageFormat::from_id(u32_at(&self.data, 57)? as i32)?;
                let width = u32::from(self.data[61]);
                let height = u32::from(self.data[62]);
                if width == 0 || height == 0 {
                    return Err(Error::InvalidHeader("invalid thumbnail dimensions"));
                }
                (offset, format.image_size(width, height))
            }
            _ => {
                let tail = self.data.get(offset..).ok_or(Error::Truncated)?;
                let length = u32_at(tail, 0)? as usize;
                (offset + size_of::<u32>(), length)
            }
        };
        let end = start
            .checked_add(length)
            .filter(|&end| end <= self.data.len())
            .ok_or(Error::Truncated)?;
        Ok(start..end)
    }
}

fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8], Error> {
    let (record, remainder) = data
        .split_at_checked(size)
        .ok_or(Error::InvalidParticleSheet("truncated sheet data"))?;
    *data = remainder;
    Ok(record)
}

fn coordinates(data: &[u8]) -> Result<[f32; 4], Error> {
    let [left, top, right, bottom] = [
        f32_at(data, 0)?,
        f32_at(data, 4)?,
        f32_at(data, 8)?,
        f32_at(data, 12)?,
    ];
    if 0.0 <= left && left < right && right <= 1.0 && 0.0 <= top && top < bottom && bottom <= 1.0 {
        Ok([left, top, right, bottom])
    } else {
        Err(Error::InvalidParticleSheet("invalid texture coordinates"))
    }
}
