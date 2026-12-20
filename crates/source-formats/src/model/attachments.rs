use std::collections::{BTreeMap, BTreeSet};
use std::io;

use glam::DAffine3;

use super::{Attachment, bones::MAX_BONES, invalid, reader::Reader};
use crate::mdl::{MAX_MODEL_BYTES, ModelHeader, model_path};

pub const MAX_ATTACHMENTS: usize = 1024;
pub const WORLD_ALIGN: u32 = 0x10000;
const MAX_GROUPS: usize = 64;
const MAX_DEPTH: usize = 8;

pub(super) type IncludeLoader<'a> = dyn FnMut(&str, usize) -> io::Result<Vec<u8>> + 'a;

pub(super) fn parse(reader: &Reader<'_>, bones: &[DAffine3]) -> io::Result<Vec<Attachment>> {
    let mut result = Vec::new();
    append(reader, bones, None, &mut result)?;
    Ok(result)
}

pub(super) fn append_included(
    reader: &Reader<'_>,
    bones: &[DAffine3],
    load: &mut IncludeLoader<'_>,
    result: &mut Vec<Attachment>,
) -> io::Result<()> {
    let mut root = BTreeMap::new();
    let table = reader.bones(MAX_BONES)?;
    for i in 0..table.len {
        let name = super::bones::bone_name(reader, table.at(i)?)?;
        if root.insert(name.to_ascii_lowercase(), i).is_some() {
            return Err(invalid("Included models need unique root bone names"));
        }
    }
    let mut includes = Includes {
        root,
        poses: bones,
        load,
        active: BTreeSet::new(),
        remaining: MAX_MODEL_BYTES,
        groups: MAX_GROUPS,
    };
    includes.append_children(reader, result)
}

struct Includes<'a, 'loader> {
    root: BTreeMap<String, usize>,
    poses: &'a [DAffine3],
    load: &'a mut IncludeLoader<'loader>,
    active: BTreeSet<String>,
    remaining: usize,
    groups: usize,
}

impl Includes<'_, '_> {
    fn append_children(
        &mut self,
        reader: &Reader<'_>,
        result: &mut Vec<Attachment>,
    ) -> io::Result<()> {
        let groups = reader.table(0, 336, 340, 8, self.groups)?;
        self.groups -= groups.len;
        for i in 0..groups.len {
            let path = reader.string(reader.relative(groups.at(i)?, 4)?)?;
            let path = model_path(&path).map_err(|e| invalid(&e))?;
            if self.active.len() == MAX_DEPTH || !self.active.insert(path.clone()) {
                return Err(invalid(&format!(
                    "Cyclic or too deeply nested MDL include {path}"
                )));
            }
            let bytes = (self.load)(&path, self.remaining)?;
            self.remaining = self
                .remaining
                .checked_sub(bytes.len())
                .ok_or_else(|| invalid("MDL includes exceed 64 MiB"))?;
            self.append_group(&bytes, result)
                .map_err(|e| invalid(&format!("{path}: {e}")))?;
            self.active.remove(&path);
        }
        Ok(())
    }

    fn append_group(&mut self, data: &[u8], result: &mut Vec<Attachment>) -> io::Result<()> {
        ModelHeader::parse(data)?;
        let reader = Reader::new(data, 344)?;
        if reader.count(240, MAX_ATTACHMENTS)? > 0 {
            let bones = reader.bones(MAX_BONES)?;
            let mut remap = Vec::with_capacity(bones.len);
            for i in 0..bones.len {
                let name = super::bones::bone_name(&reader, bones.at(i)?)?;
                remap.push(self.root.get(&name.to_ascii_lowercase()).copied());
            }
            append(&reader, self.poses, Some(&remap), result)?;
        }
        self.append_children(&reader, result)
    }
}

fn append(
    reader: &Reader<'_>,
    poses: &[DAffine3],
    remap: Option<&[Option<usize>]>,
    result: &mut Vec<Attachment>,
) -> io::Result<()> {
    let table = reader.table(0, 240, 244, 92, MAX_ATTACHMENTS)?;
    let previous = result
        .iter()
        .map(|entry| entry.name.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    for index in 0..table.len {
        let base = table.at(index)?;
        let bone = reader.count(base + 8, MAX_BONES)?;
        let bone = match remap {
            None => bone,
            Some(indices) => match indices.get(bone) {
                None => {
                    return Err(invalid(
                        "MDL attachment bone is outside its included skeleton",
                    ));
                }
                Some(None) => continue,
                Some(Some(index)) => *index,
            },
        };
        let name = reader.string(reader.relative(base, 0)?)?;
        if name.is_empty() {
            return Err(invalid("MDL attachment name cannot be empty"));
        }
        if !previous.is_empty() && previous.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        if result.len() == MAX_ATTACHMENTS {
            return Err(invalid("MDL attachment count exceeds 1024 after includes"));
        }
        let pose = poses
            .get(bone)
            .ok_or_else(|| invalid("MDL attachment bone is outside its hierarchy"))?;
        let transform = *pose * reader.affine(base + 12)?;
        let flags = reader.int(base + 4)? as u32;
        if !transform.is_finite()
            || transform.translation.abs().max_element() > 65536.0
            || transform
                .matrix3
                .to_cols_array()
                .iter()
                .any(|value| value.abs() > 65536.0)
            || (flags & WORLD_ALIGN == 0 && transform.matrix3.determinant().abs() < 1e-9)
        {
            return Err(invalid(
                "MDL reference attachment transform exceeds its bounds",
            ));
        }
        result.push(Attachment {
            name,
            bone,
            flags,
            transform,
        });
    }
    Ok(())
}
