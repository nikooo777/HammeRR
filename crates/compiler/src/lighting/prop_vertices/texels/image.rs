use super::{Budget, DVec3};

const EMPTY: usize = usize::MAX;

pub(super) fn encode(
    size: [u32; 2],
    mut radiance: Vec<DVec3>,
    mut weights: Vec<f64>,
    budget: &mut Budget<'_>,
) -> Result<Vec<u8>, String> {
    let [width, height] = size.map(|side| side as usize);
    if radiance.len() != width * height || weights.len() != radiance.len() {
        return Err("Prop lightmap radiance and coverage dimensions differ".into());
    }
    let levels = source_formats::ppl::mip_count(size);
    let dimensions = (0..levels).map(|level| ((width >> level).max(1), (height >> level).max(1)));
    let bytes = dimensions.clone().map(|(w, h)| w * h * 3).sum();
    let _output = budget.reserve::<u8>(bytes)?;
    let mut rgb = Vec::with_capacity(bytes);
    let power = f64::from(2.2_f32);
    let maximum = 2.0_f64.powf(power);
    for (w, h) in dimensions {
        let start = rgb.len();
        let count = w * h;
        let mut covered = 0;
        for y in 0..h {
            budget.consume(w)?;
            for index in y * w..(y + 1) * w {
                let weight = weights[index];
                let light = radiance[index];
                if !weight.is_finite()
                    || weight < 0.0
                    || !light.is_finite()
                    || light.min_element() < 0.0
                {
                    return Err("Invalid prop lightmap radiance or coverage".into());
                }
                if weight == 0.0 {
                    if light != DVec3::ZERO {
                        return Err("Uncovered prop lightmap texel has nonzero radiance".into());
                    }
                    rgb.extend_from_slice(&[0; 3]);
                    continue;
                }
                let linear = light / weight / 255.0;
                if !linear.is_finite() || linear.max_element() > maximum {
                    return Err(format!(
                        "Prop lightmap pixel ({}, {}) at {w}×{h} exceeds the RGB888 linear range 0–{maximum:.3}. Reduce the light intensity or turn off Bake lightmap.",
                        index % w,
                        index / w
                    ));
                }
                covered += 1;
                rgb.extend_from_slice(
                    &linear.to_array().map(|value| {
                        (value.powf(1.0 / power) * 0.5 * 255.0).round_ties_even() as u8
                    }),
                );
            }
        }
        if covered == 0 {
            return Err("Prop lightmap has no covered texels".into());
        }
        if covered < count {
            fill_gutters(w, h, &weights[..count], &mut rgb[start..], budget)?;
        }
        if count > 1 {
            budget.consume(count)?;
            let next_width = (w / 2).max(1);
            for index in 0..count {
                let target = (index / w / 2) * next_width + (index % w / 2);
                let light = radiance[index];
                let weight = weights[index];
                if (index / w).is_multiple_of(2) && (index % w).is_multiple_of(2) {
                    radiance[target] = light;
                    weights[target] = weight;
                } else {
                    radiance[target] += light;
                    weights[target] += weight;
                }
            }
        }
    }
    Ok(rgb)
}

struct Site {
    source: usize,
    center: i32,
    intercept: i32,
    start: i32,
}

fn fill_gutters(
    width: usize,
    height: usize,
    weights: &[f64],
    rgb: &mut [u8],
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    let _sources = budget.reserve::<usize>(weights.len())?;
    let capacity = 3 * width.max(height);
    let _sites = budget.reserve::<Site>(capacity)?;
    let mut sites = Vec::<Site>::with_capacity(capacity);
    budget.consume(weights.len())?;
    let mut nearest: Vec<usize> = weights
        .iter()
        .enumerate()
        .map(|(index, &weight)| if weight > 0.0 { index } else { EMPTY })
        .collect();
    // The lower envelope of squared distances over three periods gives exact wrapped nearest sites.
    for (length, lines, stride, step) in [(width, height, 1, width), (height, width, width, 1)] {
        let n = length as i32;
        for line in 0..lines {
            budget.consume(7 * length)?;
            sites.clear();
            let base = line * step;
            for center in -n..2 * n {
                let index = base + center.rem_euclid(n) as usize * stride;
                let source = nearest[index];
                if source == EMPTY {
                    continue;
                }
                let dx = (source % width).abs_diff(index % width);
                let dx = dx.min(width - dx) as i32;
                let intercept = center * center + dx * dx;
                let mut start = i32::MIN;
                while let Some(last) = sites.last() {
                    start = (intercept - last.intercept).div_euclid(2 * (center - last.center)) + 1;
                    if start > last.start {
                        break;
                    }
                    sites.pop();
                }
                sites.push(Site {
                    source,
                    center,
                    intercept,
                    start,
                });
            }
            if sites.is_empty() {
                continue;
            }
            let mut active = 0;
            for position in 0..length {
                while active + 1 < sites.len() && sites[active + 1].start <= position as i32 {
                    active += 1;
                }
                nearest[base + position * stride] = sites[active].source;
            }
        }
    }
    budget.consume(weights.len())?;
    for (index, source) in nearest.into_iter().enumerate() {
        if source != index {
            rgb.copy_within(source * 3..source * 3 + 3, index * 3);
        }
    }
    Ok(())
}
