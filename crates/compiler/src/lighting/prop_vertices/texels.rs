use super::{
    Budget, Channel, DVec3, GeneratedAsset, LightingKind, LightingOutput, Model, Receiver,
};
use crate::prop_lighting_assets::texel_layout;
use source_formats::ppl;

mod image;
mod raster;

pub(super) fn bake(
    receiver: &Receiver,
    model: &Model,
    size: [u32; 2],
    kind: LightingKind,
    output: &mut LightingOutput,
    budget: &mut Budget<'_>,
    mut light: impl FnMut(usize, DVec3, DVec3, &mut Budget<'_>) -> Result<DVec3, String>,
) -> Result<(), String> {
    let layout = texel_layout(receiver).map_err(|e| e.to_string())?;
    let count = (size[0] * size[1]) as usize;
    let _pixels = budget.reserve::<(DVec3, f64)>(count)?;
    let mut radiance = vec![DVec3::ZERO; count];
    let mut weights = vec![0.0; count];
    raster::visit(
        model,
        size,
        budget,
        |index, triangle, point, normal, weight, budget| {
            radiance[index] += light(triangle, point, normal, budget)? * weight;
            weights[index] += weight;
            Ok(())
        },
    )?;
    let rgb = image::encode(size, radiance, weights, budget)?;
    let _encoded = budget.reserve_bytes(rgb.len())?;
    let ordinal = receiver.ordinal;
    if kind == LightingKind::Hdr {
        budget.consume(output.assets.len() + layout.encoded_len().div_ceil(64))?;
        let ldr = output
            .assets
            .iter()
            .find(|a| a.ordinal == ordinal && a.channel == Channel::Texels)
            .ok_or("Missing LDR prop lightmap for HDR comparison")?;
        let view = ppl::View::parse(&ldr.data).map_err(|e| e.to_string())?;
        let mut hdr = rgb.as_slice();
        let mut differs = false;
        for level in 0..view.mip_count() {
            let ldr = view.mip(level).map_err(|e| e.to_string())?;
            let (pixels, rest) = hdr
                .split_at_checked(ldr.len())
                .ok_or("Incomplete HDR prop lightmap")?;
            if let Some(index) = ldr.iter().zip(pixels).position(|(a, b)| a != b) {
                if output.separate.is_some() {
                    differs = true;
                    break;
                }
                let width = (size[0] >> level).max(1) as usize;
                let pixel = index / 3;
                let range = pixel * 3..pixel * 3 + 3;
                return Err(format!(
                    "Prop {ordinal} ({}) has different lightmaps at mip {level}, pixel ({}, {}): LDR RGB {:?}, HDR RGB {:?}. CS:S reads one PPL file per prop. Enable Pack static prop assets for eligible props, match the lighting or select Direct LDR.",
                    receiver.model,
                    pixel % width,
                    pixel / width,
                    &ldr[range.clone()],
                    &pixels[range]
                ));
            }
            hdr = rest;
        }
        if !differs {
            if !hdr.is_empty() {
                return Err("Unexpected extra HDR prop lightmap data".into());
            }
            return budget.absorb(0, count as u64);
        }
    }
    output.reserve(layout.encoded_len(), budget)?;
    let target = match kind {
        LightingKind::Ldr => &mut output.assets,
        LightingKind::Hdr => output
            .separate
            .as_mut()
            .ok_or("Independent lightmaps require packed prop assets")?,
    };
    target.push(GeneratedAsset {
        ordinal,
        channel: Channel::Texels,
        data: layout
            .encode(receiver.checksum, &rgb)
            .map_err(|e| e.to_string())?,
    });
    budget.absorb(0, count as u64)
}

pub(super) fn pair(
    receivers: &mut Vec<Receiver>,
    output: &mut LightingOutput,
    extra: Vec<GeneratedAsset>,
    bsp: &mut source_formats::bsp::Bsp,
    plan: &mut crate::static_prop_assets::StaticPropAssetPlan,
    budget: &mut Budget<'_>,
    control: &crate::Control,
) -> Result<(), String> {
    if receivers.len() + extra.len() > super::MAX_RECEIVERS {
        return Err("Independent prop lightmaps exceed 1024 baked prop records".into());
    }
    let first = plan.uses().len();
    let ordinals: Vec<_> = extra.iter().map(|a| a.ordinal).collect();
    let _storage = budget.reserve_bytes(super::MAX_GENERATED_BYTES * 3)?;
    budget.consume(plan.asset_bytes().div_ceil(64))?;
    plan.pair_lightmaps(bsp, &ordinals, control)
        .map_err(|e| e.to_string())?;
    let vertices: std::collections::BTreeMap<_, _> = output
        .assets
        .iter()
        .enumerate()
        .filter(|(_, a)| a.channel != Channel::Texels)
        .map(|(i, a)| ((a.ordinal, a.channel), i))
        .collect();
    for (offset, mut image) in extra.into_iter().enumerate() {
        let ordinal = image.ordinal;
        let partner = (first + offset) as u32;
        let index = receivers
            .binary_search_by_key(&ordinal, |r| r.ordinal)
            .map_err(|_| "Missing source for independent prop lightmap")?;
        let source = &mut receivers[index];
        output.allocation.grow(
            budget,
            size_of::<Receiver>()
                + source.model.len()
                + std::mem::size_of_val(source.meshes.as_slice()),
        )?;
        source.paired_ordinal = Some(partner);
        let secondary = Receiver {
            ordinal: partner,
            paired_ordinal: Some(ordinal),
            ..source.clone()
        };
        receivers.push(secondary);
        for channel in [Channel::Ldr, Channel::Hdr] {
            let &i = vertices
                .get(&(ordinal, channel))
                .ok_or("Missing vertex lighting for independent prop lightmap")?;
            output.reserve(output.assets[i].data.len(), budget)?;
            output.assets.push(GeneratedAsset {
                ordinal: partner,
                channel,
                data: output.assets[i].data.clone(),
            });
        }
        image.ordinal = partner;
        output.assets.push(image);
    }
    Ok(())
}
