use std::io;

use crate::vhv::{ALIGNMENT, MAX_LODS};

pub const SIDES: [u32; 8] = [4, 8, 16, 32, 64, 128, 256, 512];
pub const MAX_MESHES: usize = 256;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const RECORD_BYTES: usize = 32;
const VERSION: u32 = 0;
const RGB888: u32 = 2;

pub fn mip_count([width, height]: [u32; 2]) -> u32 {
    u32::BITS - width.max(height).leading_zeros()
}

fn mip_lengths(size: [u32; 2]) -> impl Iterator<Item = usize> {
    (0..mip_count(size)).map(move |level| {
        let [width, height] = size.map(|side| (side >> level).max(1) as usize);
        width * height * 3
    })
}

pub struct Layout {
    size: [u32; 2],
    lods: [u8; MAX_MESHES],
    count: usize,
    image_bytes: usize,
}

impl Layout {
    pub fn new(size: [u32; 2], lods: impl IntoIterator<Item = u32>) -> io::Result<Self> {
        if !size.iter().all(|side| SIDES.contains(side)) {
            return Err(invalid(
                "PPL dimensions must be powers of two from 4 to 512",
            ));
        }
        let mut layout = Self {
            size,
            lods: [0; MAX_MESHES],
            count: 0,
            image_bytes: mip_lengths(size).sum(),
        };
        let mut previous = 0;
        for lod in lods {
            if layout.count == MAX_MESHES {
                return Err(invalid("PPL exceeds 256 hardware sections"));
            }
            if lod >= MAX_LODS
                || (layout.count == 0 && lod != 0)
                || !(previous..=previous + 1).contains(&lod)
            {
                return Err(invalid(
                    "PPL sections require consecutive ordered LODs starting at zero",
                ));
            }
            layout.lods[layout.count] = lod as u8;
            layout.count += 1;
            previous = lod;
        }
        if layout.count == 0 || layout.encoded_len() > MAX_BYTES {
            return Err(invalid("PPL requires a nonempty layout within 16 MiB"));
        }
        Ok(layout)
    }

    fn payload_start(&self) -> usize {
        ((self.count + 1) * RECORD_BYTES).next_multiple_of(ALIGNMENT)
    }

    fn offset(&self, index: usize) -> usize {
        self.payload_start() + index * self.image_bytes
    }

    pub fn encoded_len(&self) -> usize {
        self.offset(self.count).next_multiple_of(ALIGNMENT)
    }

    fn header(&self, checksum: u32) -> [u8; RECORD_BYTES] {
        record(&[VERSION, checksum, RGB888, self.count as u32])
    }

    fn section(&self, index: usize) -> [u8; RECORD_BYTES] {
        record(&[
            u32::from(self.lods[index]),
            self.offset(index) as u32,
            self.image_bytes as u32,
            self.size[0],
            self.size[1],
        ])
    }

    pub fn encode(&self, checksum: u32, rgb: &[u8]) -> io::Result<Vec<u8>> {
        if rgb.len() != self.image_bytes {
            return Err(invalid(
                "PPL requires a complete RGB888 mip chain through 1×1",
            ));
        }
        let mut data = Vec::new();
        data.try_reserve_exact(self.encoded_len())
            .map_err(io::Error::other)?;
        data.extend_from_slice(&self.header(checksum));
        for index in 0..self.count {
            data.extend_from_slice(&self.section(index));
        }
        data.resize(self.payload_start(), 0);
        for _ in 0..self.count {
            data.extend_from_slice(rgb);
        }
        data.resize(self.encoded_len(), 0);
        Ok(data)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    checksum: u32,
    size: [u32; 2],
    directory: &'a [u8],
    rgb: &'a [u8],
}

impl<'a> View<'a> {
    pub fn parse(data: &'a [u8]) -> io::Result<Self> {
        if !(2 * RECORD_BYTES..=MAX_BYTES).contains(&data.len()) {
            return Err(invalid("PPL is truncated or exceeds 16 MiB"));
        }
        let checksum = word(data, 4);
        let count = word(data, 12) as usize;
        if !(1..=MAX_MESHES).contains(&count) {
            return Err(invalid("PPL requires 1 to 256 hardware sections"));
        }
        let end = RECORD_BYTES * (count + 1);
        let directory = data
            .get(RECORD_BYTES..end)
            .ok_or_else(|| invalid("Truncated PPL directory"))?;
        let size = [word(directory, 12), word(directory, 16)];
        let layout = Layout::new(size, section_lods(directory))?;
        if data.len() != layout.encoded_len() || data[..RECORD_BYTES] != layout.header(checksum) {
            return Err(invalid(
                "Expected a sector-aligned PPL v0 RGB888 file with a zero-reserved header",
            ));
        }
        if data[end..layout.payload_start()]
            .iter()
            .chain(&data[layout.offset(count)..])
            .any(|&byte| byte != 0)
        {
            return Err(invalid("PPL sector padding must be zero"));
        }
        let rgb = &data[layout.offset(0)..layout.offset(1)];
        for (index, section) in directory.as_chunks::<RECORD_BYTES>().0.iter().enumerate() {
            if *section != layout.section(index) {
                return Err(invalid(
                    "PPL section dimensions, byte range or reserved words differ",
                ));
            }
            if &data[layout.offset(index)..layout.offset(index + 1)] != rgb {
                return Err(invalid(
                    "PPL sections must contain the same complete mip chain",
                ));
            }
        }
        Ok(Self {
            checksum,
            size,
            directory,
            rgb,
        })
    }

    pub fn checksum(self) -> u32 {
        self.checksum
    }

    pub fn size(self) -> [u32; 2] {
        self.size
    }

    pub fn lods(self) -> impl ExactSizeIterator<Item = u32> + 'a {
        section_lods(self.directory)
    }

    pub fn mip_count(self) -> u32 {
        mip_count(self.size)
    }

    pub fn mip(self, level: u32) -> io::Result<&'a [u8]> {
        let mut offset = 0;
        for (index, bytes) in mip_lengths(self.size).enumerate() {
            if index == level as usize {
                return Ok(&self.rgb[offset..offset + bytes]);
            }
            offset += bytes;
        }
        Err(invalid("PPL mip level exceeds the image chain"))
    }
}

fn section_lods(directory: &[u8]) -> impl ExactSizeIterator<Item = u32> + '_ {
    directory
        .as_chunks::<RECORD_BYTES>()
        .0
        .iter()
        .map(|section| word(section, 0))
}

fn record(fields: &[u32]) -> [u8; RECORD_BYTES] {
    let mut bytes = [0; RECORD_BYTES];
    for (field, dest) in fields.iter().zip(bytes.as_chunks_mut::<4>().0) {
        dest.copy_from_slice(&field.to_le_bytes());
    }
    bytes
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
