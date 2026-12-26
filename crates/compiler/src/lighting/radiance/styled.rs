use glam::{DVec2, DVec3};
use source_formats::bsp::{Face, TexInfo};
use std::{collections::BTreeSet, sync::Arc};

use super::{Budget, Geometry, Map, Radiance, SurfaceIndex};
use crate::lighting::emission::{NativePatch, native::Writer};
use crate::lighting::props::Assets;

impl SurfaceIndex {
    pub(in crate::lighting) fn write_styled_lights(
        &self,
        map: &Map<'_>,
        faces: &[Face],
        infos: &[TexInfo],
        assets: &mut Assets<'_, '_>,
        writer: &mut Writer<'_>,
        budget: &mut Budget<'_>,
    ) -> Result<(), String> {
        let mut checked = BTreeSet::new();
        let mut allocation = budget.reserve_bytes(0)?;
        for surface in self.geometry.objects() {
            budget.consume(1)?;
            let source = &self.radiance[surface.source];
            if source.extras.is_empty() {
                continue;
            }
            let face = source.face.ok_or("Styled radiance has no map face")?;
            let texinfo = faces[face].texinfo as usize;
            let index = if faces[face].dispinfo >= 0 {
                map.terrains[faces[face].dispinfo as usize].material
            } else {
                map.texdata[infos[texinfo].texdata as usize]
            };
            let material = map.materials.get(index);
            let (points, equation, world_plane) = match &surface.geometry {
                Geometry::Brush { fan, index } => {
                    let boundary = source
                        .boundary
                        .as_ref()
                        .ok_or("Styled brush source has no boundary")?;
                    (
                        fan.triangles[*index].positions(),
                        boundary.equation,
                        (source.frame.entity == 0).then_some(boundary.plane),
                    )
                }
                Geometry::Terrain(triangle) => {
                    let points = triangle.positions();
                    (
                        points,
                        map_core::Plane {
                            normal: surface.normal,
                            dist: surface.normal.dot(points[0]),
                        },
                        None,
                    )
                }
                Geometry::Prop { .. } => {
                    return Err("Styled reflection from static-prop vertices is unavailable".into());
                }
            };
            budget.consume(64 + 3 * source.frame.transform_work())?;
            let uv = std::array::from_fn(|i| {
                source.luxel(points[i], surface.coordinates.map(|coords| coords[i]))
            });
            let averages = source
                .triangle_means(uv, budget)
                .map_err(|error| format!("face:{face} reflected lighting: {error}"))?;
            if averages.iter().all(|&mean| mean == DVec3::ZERO) {
                continue;
            }
            crate::lighting::emission::admit_opaque_material(
                index,
                map,
                assets,
                &mut checked,
                &mut allocation,
                budget,
            )
            .map_err(|error| format!("face:{face} switchable model bounces: {error}"))?;
            if !material
                .texture_metrics()?
                .reflectivity_source
                .is_measured_or_authored()
            {
                return Err(format!(
                    "face:{face} material {}: switchable model bounces need measured or authored reflectivity",
                    material.name
                ));
            }
            let [a, b, c] = points.map(|p| source.frame.point(p));
            let name = Arc::from(material.name.as_str());
            for (layer, radiance) in source.extras.iter().zip(averages) {
                if radiance == DVec3::ZERO {
                    continue;
                }
                writer
                    .push(
                        NativePatch {
                            face,
                            material: &name,
                            points: &[a, c, b],
                            equation,
                            world_plane,
                            texinfo,
                            radiance,
                            style: layer.style,
                        },
                        budget,
                    )
                    .map_err(|error| {
                        format!(
                            "face:{face} style {} reflected lighting: {error}",
                            layer.style
                        )
                    })?;
            }
        }
        Ok(())
    }
}

impl Radiance {
    fn triangle_means(
        &self,
        uv: [DVec2; 3],
        budget: &mut Budget<'_>,
    ) -> Result<[DVec3; 3], String> {
        if uv.iter().any(|p| !p.is_finite()) || self.dimensions.contains(&0) {
            return Err("Missing or invalid lightmap coordinates".into());
        }
        let mut sum = [DVec3::ZERO; 3];
        self.integrate(uv, 1.0, &mut sum, budget)?;
        Ok(sum)
    }

    fn integrate(
        &self,
        uv: [DVec2; 3],
        weight: f64,
        sum: &mut [DVec3; 3],
        budget: &mut Budget<'_>,
    ) -> Result<(), String> {
        budget.consume(48)?;
        for axis in 0..2 {
            let [u, v, w] = uv.map(|p| p[axis]);
            let lo = (u.min(v).min(w).floor() + 1.0).max(0.0);
            let hi = (u.max(v).max(w).ceil() - 1.0).min((self.dimensions[axis] - 1) as f64);
            if lo > hi {
                continue;
            }
            let cut = ((lo + hi) * 0.5).floor();
            let mut ordered = uv;
            ordered.sort_unstable_by(|a, b| a[axis].total_cmp(&b[axis]));
            if ordered[1][axis] <= cut {
                ordered.reverse();
            }
            let [a, b, c] = ordered;
            // Area ratios from edge lengths avoid cancellation at grid corners.
            let split = |end: DVec2| {
                let start_delta = (cut - a[axis]).abs();
                let end_delta = (end[axis] - cut).abs();
                let length = start_delta + end_delta;
                let (t, rest) = (start_delta / length, end_delta / length);
                let mut point = if t <= rest {
                    a + (end - a) * t
                } else {
                    end + (a - end) * rest
                };
                point[axis] = cut;
                (point, t, rest)
            };
            let (d, ab, db) = split(b);
            let (e, ac, ec) = split(c);
            for (part, fraction) in [([a, d, e], ab * ac), ([d, b, c], db), ([d, e, c], ab * ec)] {
                if fraction > 0.0 {
                    self.integrate(part, weight * fraction, sum, budget)?;
                }
            }
            return Ok(());
        }
        budget.consume(3 * super::SOURCE_SAMPLE_WORK * self.extras.len())?;
        // Edge midpoints integrate a bilinear lightmap exactly inside one cell.
        let [a, b, c] = uv;
        for mid in [a + b, b + c, c + a] {
            for (total, layer) in sum.iter_mut().zip(&self.extras) {
                *total += self.sample(&layer.samples, mid * 0.5) * (weight / 3.0);
            }
        }
        Ok(())
    }
}
