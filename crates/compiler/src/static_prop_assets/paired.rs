use std::collections::{BTreeMap, BTreeSet};
use std::io;

use sha2::{Digest, Sha256};
use source_formats::bsp::{PakEntry, PakLimits};
use source_formats::keyvalues::{self, Node};
use source_formats::model::{self, HardwareLimits};
use source_formats::vmt::Material;

use super::closure::{canonical_model_path, reserve_lookup};
use super::{MAX_MATERIAL_TOTAL_BYTES, checkpoint, invalid, material};
use crate::Control;

#[derive(Default)]
pub(super) struct Budget {
    lookups: usize,
    material_bytes: usize,
    generated_entries: usize,
    generated_bytes: usize,
}

pub(super) fn generate(
    original: &str,
    physics: bool,
    entries: &BTreeMap<&str, &[u8]>,
    limits: PakLimits,
    budget: &mut Budget,
    control: &Control,
) -> io::Result<(i32, Vec<PakEntry>)> {
    checkpoint(control)?;
    canonical_model_path(original)?;
    let mut digest = Sha256::new_with_prefix(b"hrr_ppl_v1");
    let mut source = |path: &str| {
        let bytes = entries
            .get(path)
            .copied()
            .ok_or_else(|| invalid(format!("Missing paired prop lightmap source: {path}")))?;
        if path.len() > limits.max_name_bytes || bytes.len() > limits.max_entry_bytes {
            return Err(invalid(format!(
                "Paired prop source exceeds PAK limits: {path}"
            )));
        }
        for field in [path.as_bytes(), bytes] {
            digest.update((field.len() as u64).to_le_bytes());
            for chunk in field.chunks(64 * 1024) {
                checkpoint(control)?;
                digest.update(chunk);
            }
        }
        Ok(bytes)
    };
    let stem = original.strip_suffix(".mdl").unwrap();
    let mdl = source(original)?;
    let vvd = source(&format!("{stem}.vvd"))?;
    let vtx = source(&format!("{stem}.dx90.vtx"))?;
    let phy = physics
        .then(|| source(&format!("{stem}.phy")))
        .transpose()?;
    let model::MaterialResources {
        header,
        names,
        directories,
    } = model::material_resources(mdl)?;
    let skins = header.skins;
    if names.len() > model::MAX_PAIRED_SOURCE_MATERIALS || skins > model::MAX_PAIRED_SOURCE_SKINS {
        return Err(invalid(format!(
            "Independent prop lightmaps support at most {} materials and {} skins",
            model::MAX_PAIRED_SOURCE_MATERIALS,
            model::MAX_PAIRED_SOURCE_SKINS
        )));
    }
    let mut textures = BTreeSet::new();
    let mut materials = Vec::with_capacity(names.len());
    for name in names {
        checkpoint(control)?;
        let path = material_path(&name, &directories, entries, &mut budget.lookups, limits)?;
        let material = Material::load_with_reader(&path, &mut |name| {
            let bytes = source(name)?;
            budget.material_bytes = budget
                .material_bytes
                .checked_add(bytes.len())
                .filter(|&size| size <= MAX_MATERIAL_TOTAL_BYTES)
                .ok_or_else(|| invalid("Paired prop material reads exceed the byte budget"))?;
            match material::dependency(name, bytes)? {
                material::Dependency::Texture(texture, _)
                | material::Dependency::EditedInclude { texture, .. } => {
                    textures.insert(texture);
                }
                material::Dependency::Include(_) => {}
            }
            Ok(Some(bytes.to_vec()))
        })
        .map_err(|error| {
            invalid(format!(
                "Cannot resolve paired prop material {path}: {error}"
            ))
        })?
        .ok_or_else(|| invalid(format!("Missing paired prop material: {path}")))?;
        material::validate_paired(&material)
            .map_err(|error| invalid(format!("{path}: {error}")))?;
        materials.push(material);
    }
    for texture in textures {
        source(&texture)?;
    }
    let digest = format!("{:x}", digest.finalize());
    let stem = format!("models/hrr_ppl/{}", &digest[..40]);
    let model_path = format!("{stem}.mdl");
    let directory = format!("{stem}/");
    let generated = model::paired_lightmap_mdl(mdl, &model_path, &directory)?;
    let vvd_path = format!("{stem}.vvd");
    let vtx_path = format!("{stem}.dx90.vtx");
    model::validate_portable_static(
        &model_path,
        &generated,
        vvd,
        vtx,
        HardwareLimits::default(),
        &mut |_| checkpoint(control),
    )?;
    checkpoint(control)?;
    let mut files = vec![
        PakEntry {
            name: model_path,
            data: generated,
        },
        PakEntry {
            name: vvd_path,
            data: vvd.to_vec(),
        },
        PakEntry {
            name: vtx_path,
            data: vtx.to_vec(),
        },
    ];
    for (channel, hidden) in [("ldr", "hdr?$no_draw"), ("hdr", "ldr?$no_draw")] {
        for (index, material) in materials.iter().enumerate() {
            checkpoint(control)?;
            let name = model::paired_material_name(channel, index);
            files.push(skin(material, &directory, &name, hidden)?);
        }
    }
    if let Some(data) = phy {
        files.push(PakEntry {
            name: format!("{stem}.phy"),
            data: data.to_vec(),
        });
    }
    budget.generated_entries += files.len();
    for file in &files {
        budget.generated_bytes += file.data.len();
        if budget.generated_entries > limits.max_entries
            || budget.generated_bytes > limits.max_total_bytes
            || file.name.len() > limits.max_name_bytes
            || file.data.len() > limits.max_entry_bytes
        {
            return Err(invalid("Paired prop lightmap assets exceed PAK limits"));
        }
    }
    Ok((skins as i32, files))
}

fn material_path(
    name: &str,
    directories: &[String],
    entries: &BTreeMap<&str, &[u8]>,
    lookups: &mut usize,
    limits: PakLimits,
) -> io::Result<String> {
    for candidate in model::material_candidates(name, directories) {
        let path = material::logical_path(&candidate, "vmt")?;
        reserve_lookup(&path, lookups, limits)?;
        if entries.contains_key(path.as_str()) {
            return Ok(path);
        }
    }
    Err(invalid(format!("Missing paired prop material: {name}")))
}

fn skin(material: &Material, directory: &str, name: &str, hidden: &str) -> io::Result<PakEntry> {
    let mut skin = material.clone();
    skin.params.push((hidden.into(), "1".into()));
    let parameters = skin
        .params
        .iter()
        .map(|(key, value)| Node::string(key, value))
        .collect();
    let root = Node::block("VertexLitGeneric", parameters);
    let text = keyvalues::try_write(&[root], &Default::default()).map_err(io::Error::other)?;
    if Material::parse(&text).map_err(io::Error::other)? != skin {
        return Err(invalid(
            "Generated prop lightmap material did not round trip",
        ));
    }
    Ok(PakEntry {
        name: material::logical_path(&format!("{directory}{name}"), "vmt")?,
        data: text.into_bytes(),
    })
}
