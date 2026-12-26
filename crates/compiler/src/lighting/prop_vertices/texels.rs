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
    if kind == LightingKind::Ldr {
        output.reserve(layout.encoded_len(), budget)?;
    }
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
    if kind == LightingKind::Ldr {
        let data = layout
            .encode(receiver.checksum, &rgb)
            .map_err(|e| e.to_string())?;
        output.assets.push(GeneratedAsset {
            ordinal,
            channel: Channel::Texels,
            data,
        });
    } else {
        budget.consume(output.assets.len() + layout.encoded_len().div_ceil(64))?;
        let ldr = output
            .assets
            .iter()
            .find(|a| a.ordinal == ordinal && a.channel == Channel::Texels)
            .ok_or("Missing LDR prop lightmap for HDR comparison")?;
        let view = ppl::View::parse(&ldr.data).map_err(|e| e.to_string())?;
        let mut hdr = rgb.as_slice();
        for level in 0..view.mip_count() {
            let ldr = view.mip(level).map_err(|e| e.to_string())?;
            let (pixels, rest) = hdr
                .split_at_checked(ldr.len())
                .ok_or("Incomplete HDR prop lightmap")?;
            if let Some(index) = ldr.iter().zip(pixels).position(|(a, b)| a != b) {
                let width = (size[0] >> level).max(1) as usize;
                let pixel = index / 3;
                let range = pixel * 3..pixel * 3 + 3;
                return Err(format!(
                    "Prop {ordinal} ({}) has different lightmaps at mip {level}, pixel ({}, {}): LDR RGB {:?}, HDR RGB {:?}. CS:S reads one PPL file per prop. Match the lighting, select Direct LDR or turn off Bake lightmap.",
                    receiver.model,
                    pixel % width,
                    pixel / width,
                    &ldr[range.clone()],
                    &pixels[range]
                ));
            }
            hdr = rest;
        }
        if !hdr.is_empty() {
            return Err("Unexpected extra HDR prop lightmap data".into());
        }
    }
    budget.absorb(0, count as u64)
}
