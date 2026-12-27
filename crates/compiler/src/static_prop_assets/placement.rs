use std::collections::{BTreeMap, BTreeSet};
use std::io;

use serde::{Deserialize, Serialize};
use source_formats::bsp::{self, Bsp, Leaf, PakEntry, PakLimits, StaticProps};

use super::{StaticPropAssetPlan, checkpoint, closure::Roots, invalid, paired};
use crate::Control;

const STATIC_BUCKET: usize = 4096;
const AREA_LEAVES: u16 = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LightmapPair {
    pub(super) ordinal: u32,
    pub(super) model: u16,
}

impl StaticPropAssetPlan {
    pub(crate) fn lightmap_sources(&self) -> impl Iterator<Item = usize> + '_ {
        self.pairs.iter().map(|pair| pair.ordinal as usize)
    }

    pub(crate) fn pair_lightmaps(
        &mut self,
        bsp: &mut Bsp,
        ordinals: &[u32],
        control: &Control,
    ) -> io::Result<()> {
        let mut props = bsp
            .static_props()?
            .ok_or_else(|| invalid("Missing static props"))?;
        let pairs = ordinals
            .iter()
            .map(|&ordinal| {
                let prop = props
                    .props
                    .get(ordinal as usize)
                    .ok_or_else(|| invalid("Missing lightmapped prop"))?;
                Ok(LightmapPair {
                    ordinal,
                    model: prop.model,
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        let entries = self
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.data.as_slice()))
            .collect();
        let generated = expand(
            &mut props,
            bsp.records::<Leaf>()?.len(),
            &pairs,
            &entries,
            self.limits,
            control,
        )?;
        bsp.set_static_props(&props)?;
        self.roots = Roots::from_bsp(bsp)?;
        self.pairs = pairs;
        self.entries.extend(generated);
        self.attach(bsp, control)?;
        self.combined_pak_bytes = bsp.lumps[bsp::lump::PAKFILE].data.len();
        Ok(())
    }
}

fn expand(
    props: &mut StaticProps,
    leaves: usize,
    pairs: &[LightmapPair],
    entries: &BTreeMap<&str, &[u8]>,
    limits: PakLimits,
    control: &Control,
) -> io::Result<Vec<PakEntry>> {
    let count = props.props.len();
    if leaves + count + pairs.len() > STATIC_BUCKET {
        return Err(invalid(format!(
            "Independent prop lightmaps need {leaves} leaf markers and {} static props. The CS:S render list holds {STATIC_BUCKET} entries.",
            count + pairs.len()
        )));
    }
    let physics: BTreeSet<_> = pairs
        .iter()
        .filter_map(|pair| {
            let prop = props.props.get(pair.ordinal as usize)?;
            (prop.solid == 6).then_some(prop.model)
        })
        .collect();
    let mut generated = Vec::new();
    let mut models = BTreeMap::new();
    let mut previous = None;
    let mut budget = paired::Budget::default();
    for pair in pairs {
        checkpoint(control)?;
        let ordinal = pair.ordinal as usize;
        if ordinal >= count || previous.is_some_and(|last| ordinal <= last) {
            return Err(invalid("Invalid independent prop lightmap order"));
        }
        previous = Some(ordinal);
        let prop = &props.props[ordinal];
        if prop.model != pair.model
            || prop.flags & 64 != 0
            || prop.dx_levels != [0; 2]
            || prop.leaf_count == 0
            || prop.leaf_count > AREA_LEAVES
        {
            return Err(invalid(format!(
                "Prop {ordinal} needs different LDR and HDR lightmaps. Enable vertex lighting, use unrestricted DX levels and keep the prop in 1 to {AREA_LEAVES} leaves."
            )));
        }
        let (model, skins) = match models.get(&pair.model) {
            Some(&model) => model,
            None => {
                let path = props.model_name(usize::from(pair.model))?;
                let (skins, files) = paired::generate(
                    path,
                    physics.contains(&pair.model),
                    entries,
                    limits,
                    &mut budget,
                    control,
                )
                .map_err(|error| {
                    invalid(format!(
                        "Independent lightmaps for prop {ordinal} ({path}): {error}"
                    ))
                })?;
                let model = props.models.len();
                if model >= bsp::MAX_STATIC_PROP_MODELS {
                    return Err(invalid(
                        "Independent prop lightmaps exceed the model dictionary limit",
                    ));
                }
                props
                    .models
                    .push(StaticProps::model_record(&files[0].name)?);
                generated.extend(files);
                let generated_model = (model as u16, skins);
                models.insert(pair.model, generated_model);
                generated_model
            }
        };
        if !(0..skins).contains(&prop.skin) {
            return Err(invalid(format!(
                "Prop {ordinal} skin {} exceeds the original model families",
                prop.skin
            )));
        }
        props.props[ordinal].model = model;
        let mut hdr = props.props[ordinal].clone();
        hdr.skin = hdr
            .skin
            .checked_add(skins)
            .ok_or_else(|| invalid("Paired prop skin overflow"))?;
        hdr.solid = 0;
        props.props.push(hdr);
    }
    Ok(generated)
}

pub(super) fn verify(
    bsp: &Bsp,
    roots: &mut Roots,
    pairs: &[LightmapPair],
    entries: &BTreeMap<&str, &[u8]>,
    limits: PakLimits,
    control: &Control,
) -> io::Result<BTreeSet<String>> {
    if pairs.is_empty() {
        return Ok(BTreeSet::new());
    }
    let count = roots
        .uses
        .len()
        .checked_sub(pairs.len())
        .ok_or_else(|| invalid("Missing paired props"))?;
    let models = roots
        .models
        .len()
        .checked_sub(pairs.iter().map(|p| p.model).collect::<BTreeSet<_>>().len())
        .ok_or_else(|| invalid("Missing paired models"))?;
    let native = bsp
        .static_props()?
        .ok_or_else(|| invalid("Missing paired prop table"))?;
    let mut props = native.clone();
    props.props.truncate(count);
    props.models.truncate(models);
    roots.uses.truncate(count);
    roots.models.truncate(models);
    for pair in pairs {
        let ordinal = pair.ordinal as usize;
        if ordinal >= count || usize::from(pair.model) >= models {
            return Err(invalid("Invalid paired prop source"));
        }
        props.props[ordinal].model = pair.model;
        roots.uses[ordinal].model = pair.model;
    }
    if roots.uses.iter().any(|u| usize::from(u.model) >= models) {
        return Err(invalid("Unexpected use of a generated prop skin"));
    }
    let files = expand(
        &mut props,
        bsp.records::<Leaf>()?.len(),
        pairs,
        entries,
        limits,
        control,
    )?;
    if props != native {
        return Err(invalid("Paired prop placements differ from their source"));
    }
    let mut paths = BTreeSet::new();
    for file in files {
        if entries.get(file.name.as_str()).copied() != Some(file.data.as_slice())
            || !paths.insert(file.name)
        {
            return Err(invalid(
                "Generated prop model or material differs from the paired skin data",
            ));
        }
    }
    Ok(paths)
}
