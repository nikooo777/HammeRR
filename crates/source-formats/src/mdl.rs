use std::ffi::CStr;
use std::io;

use crate::gamefs::asset_relative;
use crate::keyvalues::{self, Node};

pub const MAX_MODEL_BYTES: usize = 64 * 1024 * 1024;
pub const REQUIRED_MESH: [&str; 2] = [".vvd", ".dx90.vtx"];
pub const STATIC_PROP_FLAG: u32 = 0x10;
const HEADER_BYTES: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelHeader {
    pub checksum: i32,
    pub flags: u32,
    pub hull_mins: [f32; 3],
    pub hull_maxs: [f32; 3],
    pub render_mins: [f32; 3],
    pub render_maxs: [f32; 3],
    pub illumination: [f32; 3],
    pub skins: usize,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn integer(data: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn vector(data: &[u8], offset: usize) -> [f32; 3] {
    std::array::from_fn(|i| {
        f32::from_le_bytes(data[offset + i * 4..offset + i * 4 + 4].try_into().unwrap())
    })
}

impl ModelHeader {
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        if data.len() < HEADER_BYTES || data.len() > MAX_MODEL_BYTES || &data[..4] != b"IDST" {
            return Err(invalid("model header size or IDST magic is invalid"));
        }
        if ![44, 48].contains(&integer(data, 4)) {
            return Err(invalid("only Source MDL versions 44 and 48 are supported"));
        }
        if integer(data, 76) as usize != data.len() {
            return Err(invalid("model declared length does not match its file"));
        }
        let skins = integer(data, 224);
        if !(1..=65_535).contains(&skins) {
            return Err(invalid("model skin-family count exceeds supported bounds"));
        }
        let result = Self {
            checksum: integer(data, 8),
            flags: integer(data, 152) as u32,
            hull_mins: vector(data, 104),
            hull_maxs: vector(data, 116),
            render_mins: vector(data, 128),
            render_maxs: vector(data, 140),
            illumination: vector(data, 92),
            skins: skins as usize,
        };
        if result.illumination.iter().any(|v| !v.is_finite()) {
            return Err(invalid("model illumination position must be finite"));
        }
        for (mins, maxs) in [
            (result.hull_mins, result.hull_maxs),
            (result.render_mins, result.render_maxs),
        ] {
            if (0..3).any(|i| !mins[i].is_finite() || !maxs[i].is_finite() || mins[i] > maxs[i]) {
                return Err(invalid("model bounds must be finite and ordered"));
            }
        }
        Ok(result)
    }

    pub fn is_static_prop(self) -> bool {
        self.flags & STATIC_PROP_FLAG != 0
    }

    pub fn require_transparency(self) -> io::Result<()> {
        const FORCE_OPAQUE: u32 = 0x04;
        if self.flags & FORCE_OPAQUE != 0 {
            return Err(invalid(
                "The MDL forces opaque rendering for a transparent material",
            ));
        }
        Ok(())
    }

    pub fn render_bounds(self) -> [[f32; 3]; 2] {
        if self.render_mins == [0.0; 3] && self.render_maxs == [0.0; 3] {
            [self.hull_mins, self.hull_maxs]
        } else {
            [self.render_mins, self.render_maxs]
        }
    }
}

fn physics_parts<'a>(
    data: &'a [u8],
    checksum: i32,
    mut inspect: impl FnMut(&'a [u8]) -> io::Result<()>,
) -> io::Result<(usize, &'a CStr)> {
    if data.len() < 16 || data.len() > crate::bsp::MAX_PHYSICS_BYTES {
        return Err(invalid("model physics file size is invalid"));
    }
    let count = integer(data, 8);
    if integer(data, 0) != 16
        || integer(data, 4) != 0
        || integer(data, 12) != checksum
        || !(1..=1024).contains(&count)
    {
        return Err(invalid("model physics header/count/checksum is invalid"));
    }
    let mut payload = &data[16..];
    for _ in 0..count {
        let (size, tail) = payload
            .split_at_checked(4)
            .ok_or_else(|| invalid("model physics solid length is truncated"))?;
        let size = i32::from_le_bytes(size.try_into().unwrap());
        if size < 0 || size as usize > crate::bsp::MAX_COLLISION_BYTES {
            return Err(invalid("model physics solid size is invalid"));
        }
        let (solid, tail) = tail
            .split_at_checked(size as usize)
            .ok_or_else(|| invalid("model physics solid is truncated"))?;
        inspect(solid)?;
        payload = tail;
    }
    if payload.len() > crate::bsp::MAX_PHYSICS_KEY_BYTES {
        return Err(invalid("model physics keys exceed the size limit"));
    }
    let text = CStr::from_bytes_with_nul(payload)
        .map_err(|_| invalid("model physics keys need singly terminated text"))?;
    Ok((count as usize, text))
}

pub fn validate_physics(data: &[u8], checksum: i32) -> io::Result<usize> {
    physics_collision(data, checksum).map(|(count, _)| count)
}

pub(crate) fn physics_collision(data: &[u8], checksum: i32) -> io::Result<(usize, &[u8])> {
    let mut first = None;
    let (count, _) = physics_convex_parts(data, checksum, |body| {
        first.get_or_insert(body);
        Ok(())
    })?;
    Ok((
        count,
        first.ok_or_else(|| invalid("model physics has no collision solid"))?,
    ))
}

pub(crate) fn physics_convex_parts<'a>(
    data: &'a [u8],
    checksum: i32,
    mut inspect: impl FnMut(&'a [u8]) -> io::Result<()>,
) -> io::Result<(usize, &'a CStr)> {
    physics_parts(data, checksum, |solid| {
        let record = crate::bsp::PhysicsSolid::parse(solid)?;
        if !matches!(record.header(), crate::bsp::CollisionHeader::Convex { .. }) {
            return Err(invalid("model physics needs a supported convex solid"));
        }
        inspect(
            record
                .body()
                .ok_or_else(|| invalid("model physics has no collision body"))?,
        )
    })
}

pub struct PhysicsResources {
    pub properties: Vec<Node>,
    pub break_models: Vec<String>,
}

pub fn physics_resources(data: &[u8], checksum: i32) -> io::Result<PhysicsResources> {
    let (_, text) = physics_parts(data, checksum, |_| Ok(()))?;
    let text = text
        .to_str()
        .map_err(|_| invalid("model physics keys must be UTF-8"))?;
    let nodes = keyvalues::parse_lenient_bounded(text, 32, 16_384)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut properties = Vec::new();
    let mut break_models = Vec::new();
    for node in nodes {
        if !node.key.eq_ignore_ascii_case("break") {
            properties.push(node);
            continue;
        }
        let fields = node
            .children()
            .ok_or_else(|| invalid("physics break block must contain fields"))?;
        let mut references = fields.iter().filter(|field| {
            field.key.eq_ignore_ascii_case("model") || field.key.eq_ignore_ascii_case("ragdoll")
        });
        let (Some(reference), None) = (references.next(), references.next()) else {
            return Err(invalid(
                "physics break block needs exactly one model or ragdoll",
            ));
        };
        let value = reference
            .as_str()
            .ok_or_else(|| invalid("physics break model must be a path"))?;
        break_models.push(break_model_path(value)?);
    }
    Ok(PhysicsResources {
        properties,
        break_models,
    })
}

pub fn model_path(path: &str) -> Result<String, String> {
    if path.len() > 1024 || path.chars().any(char::is_control) || path.contains(['*', '?']) {
        return Err(
            "Use a bounded model asset path without control characters or wildcards".into(),
        );
    }
    let path = asset_relative(path).map_err(|error| error.to_string())?;
    if !path.starts_with("models/") || !path.ends_with(".mdl") {
        return Err("Model must name a models/*.mdl asset".into());
    }
    Ok(path)
}

fn break_model_path(name: &str) -> io::Result<String> {
    let mut path = asset_relative(name)?;
    if path.is_empty() || name.trim().is_empty() || name.ends_with(['/', '\\']) {
        return Err(invalid(
            "physics break model needs a nonempty relative name",
        ));
    }
    let mut length = name.len();
    let prefix = "models/";
    if !name
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    {
        length += prefix.len();
        path.insert_str(0, prefix);
    }
    if !path.ends_with(".mdl") {
        length += ".mdl".len();
        path.push_str(".mdl");
    }
    if length >= 512 || path.ends_with("/.mdl") {
        return Err(invalid(
            "physics break model name is empty or exceeds the engine buffer",
        ));
    }
    Ok(path)
}
