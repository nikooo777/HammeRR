use glam::DVec3;
use source_formats::{bsp::DisplacementInfo, vmf::DispInfo};

use super::field::BasePlane;
use super::paint::PaintField;
use super::{FIELD_WORK, PlanarField, Work, invalid, native, orient, paint, same, triangles};
use crate::clip::{TerrainBlendError, TerrainBlendMode};
use crate::{EditError, displacement::DisplacementMesh};

const BASE_WORK: usize = 16;
const LABEL_WORK: usize = 64;
const TRIANGLE_WORK: usize = 64;
pub(super) const AABB_WORK: usize = 8;
const SAT_WORK: usize = 18 * 32;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Label {
    raw: Option<u16>,
    native: u16,
    secondary: Option<bool>,
}

pub(super) fn power(mesh: &DisplacementMesh) -> Result<u32, EditError> {
    let power = (2..=4)
        .find(|&power| mesh.size == (1 << power) + 1)
        .ok_or_else(|| invalid("Terrain triangle labels require power 2, 3 or 4"))?;
    let vertices = mesh.size * mesh.size;
    if mesh.base_positions.len() != vertices
        || mesh.positions.len() != vertices
        || mesh.alphas.len() != vertices
    {
        return Err(invalid(
            "Terrain triangle labels require complete source and child grids",
        ));
    }
    Ok(power)
}

pub(super) fn projection(
    mesh: &DisplacementMesh,
    work: &mut Work,
) -> Result<(BasePlane, [usize; 2]), EditError> {
    power(mesh)?;
    work.consume(BASE_WORK * mesh.base_positions.len())
        .map_err(invalid)?;
    if mesh.base_positions.iter().any(|point| !point.is_finite()) {
        return Err(invalid("Terrain triangle field coordinates must be finite"));
    }
    let base = BasePlane::new([
        mesh.base_positions[0],
        mesh.base_positions[(mesh.size - 1) * mesh.size],
        mesh.base_positions[mesh.size * mesh.size - 1],
    ])?;
    for &point in &mesh.base_positions {
        if !base.contains(point)? {
            return Err(invalid(
                "Terrain triangle fields require one exact base plane",
            ));
        }
    }
    let axis = base.axis();
    Ok((base, [(axis + 1) % 3, (axis + 2) % 3]))
}

pub(super) fn uniform(
    info: &DispInfo,
    mesh: &DisplacementMesh,
    has_secondary_surface: bool,
    work: &mut Work,
) -> Result<bool, EditError> {
    let labels = read_labels(info, mesh, has_secondary_surface, work)?;
    Ok(labels.windows(2).all(|pair| pair[0] == pair[1]))
}

fn read_labels(
    info: &DispInfo,
    mesh: &DisplacementMesh,
    has_secondary_surface: bool,
    work: &mut Work,
) -> Result<Vec<Label>, EditError> {
    if info.power != power(mesh)? {
        return Err(invalid(
            "Terrain triangle label power differs from its grid",
        ));
    }
    let count = 2 * (mesh.size - 1).pow(2);
    work.consume(LABEL_WORK * count).map_err(invalid)?;
    let raw = triangles::source_tags(info)?;
    let native = triangles::native_tags(info, mesh)?;
    if native.len() != count || raw.as_ref().is_some_and(|raw| raw.len() != count) {
        return Err(invalid(
            "Terrain triangle labels differ from their source order",
        ));
    }
    let alpha_indices = if has_secondary_surface {
        DisplacementInfo {
            power: info.power as i32,
            ..Default::default()
        }
        .collision_triangle_indices()
        .map_err(|error| invalid(error.to_string()))?
    } else {
        Vec::new()
    };
    (0..count)
        .map(|index| {
            Ok(Label {
                raw: raw.as_ref().map(|raw| raw[index]),
                native: native[index],
                secondary: has_secondary_surface
                    .then(|| {
                        let values = alpha_indices[index].map(|index| mesh.alphas[index]);
                        for value in values {
                            paint::sample_alpha(value, TerrainBlendMode::Exact)?;
                        }
                        native::secondary_alpha_class(values.map(|value| value as f32))
                            .map_err(invalid)
                    })
                    .transpose()?,
            })
        })
        .collect()
}

pub(super) struct Projected {
    points: [DVec3; 3],
    pub(super) bounds: [[f64; 2]; 2],
    sign: i128,
}

pub(super) fn projected_bounds(points: &[DVec3], axes: [usize; 2]) -> [[f64; 2]; 2] {
    axes.map(|axis| {
        let mut bounds = [points[0][axis]; 2];
        for point in &points[1..] {
            bounds[0] = bounds[0].min(point[axis]);
            bounds[1] = bounds[1].max(point[axis]);
        }
        bounds
    })
}

pub(super) fn bounds_overlap(first: [[f64; 2]; 2], second: [[f64; 2]; 2]) -> bool {
    first
        .iter()
        .zip(second)
        .all(|(a, b)| a[1] > b[0] && b[1] > a[0])
}

impl Projected {
    pub(super) fn new(points: [DVec3; 3], axes: [usize; 2]) -> Result<Self, EditError> {
        let sign = orient(points[0], points[1], points[2], axes)?;
        if sign == 0 {
            return Err(invalid(
                "Terrain triangle labels require positive-area triangles",
            ));
        }
        let bounds = projected_bounds(&points, axes);
        Ok(Self {
            points,
            bounds,
            sign,
        })
    }

    pub(super) fn overlaps(
        &self,
        other: &Self,
        axes: [usize; 2],
        work: &mut Work,
    ) -> Result<bool, EditError> {
        if !bounds_overlap(self.bounds, other.bounds) {
            return Ok(false);
        }
        work.consume(SAT_WORK).map_err(invalid)?;
        for (first, second) in [(self, other), (other, self)] {
            for edge in 0..3 {
                let mut interior = false;
                for &point in &second.points {
                    if orient(
                        first.points[edge],
                        first.points[(edge + 1) % 3],
                        point,
                        axes,
                    )? == first.sign
                    {
                        interior = true;
                        break;
                    }
                }
                if !interior {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

struct PhysicalTriangle {
    projected: Projected,
    secondary: bool,
}

pub(super) struct PhysicalField {
    base: BasePlane,
    axes: [usize; 2],
    bounds: [[f64; 2]; 2],
    triangles: Vec<PhysicalTriangle>,
}

impl PhysicalField {
    pub(super) fn new(
        mesh: &DisplacementMesh,
        data: &source_formats::bsp::Displacements,
        indices: &[[usize; 3]],
        has_secondary_surface: bool,
        work: &mut Work,
    ) -> Result<Self, EditError> {
        paint::validate_data(mesh, data, work)?;
        let (base, axes) = projection(mesh, work)?;
        work.consume(LABEL_WORK * indices.len()).map_err(invalid)?;
        let mut triangles = Vec::with_capacity(indices.len());
        for &triangle in indices {
            if triangle.iter().any(|&index| index >= data.vertices.len()) {
                return Err(invalid(
                    "Terrain physical-material regions require valid emitted triangle indices",
                ));
            }
            let secondary = has_secondary_surface
                && native::secondary_alpha_class(triangle.map(|index| data.vertices[index].alpha))
                    .map_err(invalid)?;
            triangles.push(PhysicalTriangle {
                projected: Projected::new(triangle.map(|index| mesh.base_positions[index]), axes)?,
                secondary,
            });
        }
        if triangles.is_empty() {
            return Err(invalid(
                "Terrain physical-material regions require emitted native triangles",
            ));
        }
        Ok(Self {
            base,
            axes,
            bounds: projected_bounds(&mesh.base_positions, axes),
            triangles,
        })
    }

    pub(super) fn matches(&self, child: &Self, work: &mut Work) -> Result<bool, EditError> {
        work.consume(FIELD_WORK + AABB_WORK * self.triangles.len())
            .map_err(invalid)?;
        if self.axes != child.axes || !self.base.matches(&child.base)? {
            return Ok(false);
        }
        let candidates = self
            .triangles
            .iter()
            .filter(|source| bounds_overlap(child.bounds, source.projected.bounds))
            .collect::<Vec<_>>();
        work.consume(AABB_WORK * candidates.len() * child.triangles.len())
            .map_err(invalid)?;
        for triangle in &child.triangles {
            let mut covered = false;
            for source in &candidates {
                if !triangle
                    .projected
                    .overlaps(&source.projected, self.axes, work)?
                {
                    continue;
                }
                if triangle.secondary != source.secondary {
                    return Ok(false);
                }
                covered = true;
            }
            if !covered {
                return Err(invalid(
                    "Terrain emitted physical-material triangle has no positive-area source coverage",
                ));
            }
        }
        Ok(true)
    }
}

struct SourceTriangle {
    projected: Projected,
    label: Label,
    surface: Option<PlanarField>,
    paint: Option<PaintField>,
}

pub(super) struct TriangleField {
    base: BasePlane,
    axes: [usize; 2],
    source: Vec<SourceTriangle>,
    has_raw_tags: bool,
    has_secondary_surface: bool,
    certify_surface: bool,
    uniform_alpha: Option<f64>,
    blend_mode: TerrainBlendMode,
}

impl TriangleField {
    pub(super) fn new(
        info: &DispInfo,
        mesh: &DisplacementMesh,
        has_secondary_surface: bool,
        work: &mut Work,
    ) -> Result<Self, EditError> {
        Self::prepare(
            info,
            mesh,
            has_secondary_surface,
            false,
            TerrainBlendMode::Exact,
            work,
        )
    }

    pub(super) fn surface(
        info: &DispInfo,
        mesh: &DisplacementMesh,
        has_secondary_surface: bool,
        work: &mut Work,
    ) -> Result<Self, EditError> {
        Self::surface_with_blend_mode(
            info,
            mesh,
            has_secondary_surface,
            TerrainBlendMode::Exact,
            work,
        )
    }

    pub(super) fn surface_with_blend_mode(
        info: &DispInfo,
        mesh: &DisplacementMesh,
        has_secondary_surface: bool,
        blend_mode: TerrainBlendMode,
        work: &mut Work,
    ) -> Result<Self, EditError> {
        Self::prepare(info, mesh, has_secondary_surface, true, blend_mode, work)
    }

    fn prepare(
        info: &DispInfo,
        mesh: &DisplacementMesh,
        has_secondary_surface: bool,
        certify_surface: bool,
        blend_mode: TerrainBlendMode,
        work: &mut Work,
    ) -> Result<Self, EditError> {
        let (base, axes) = projection(mesh, work)?;
        let uniform_alpha = if certify_surface {
            work.consume(BASE_WORK * mesh.alphas.len())
                .map_err(invalid)?;
            let first = mesh.alphas[0];
            if mesh.alphas.iter().all(|&alpha| alpha == first) {
                paint::sample_alpha(first, TerrainBlendMode::Exact)?;
                (paint::sample_alpha(first, blend_mode)? == first).then_some(first)
            } else {
                None
            }
        } else {
            None
        };
        let labels = read_labels(info, mesh, has_secondary_surface, work)?;
        work.consume(
            (TRIANGLE_WORK + usize::from(certify_surface) * 16 * FIELD_WORK) * labels.len(),
        )
        .map_err(invalid)?;
        let source = mesh
            .triangles()
            .zip(labels)
            .map(|(triangle, label)| {
                Ok(SourceTriangle {
                    projected: Projected::new(
                        triangle.map(|index| mesh.base_positions[index]),
                        axes,
                    )?,
                    label,
                    surface: certify_surface
                        .then(|| {
                            PlanarField::triangle(
                                triangle.map(|index| mesh.base_positions[index]),
                                triangle.map(|index| mesh.positions[index]),
                            )
                        })
                        .transpose()?,
                    paint: (certify_surface && uniform_alpha.is_none())
                        .then(|| {
                            PaintField::triangle(
                                triangle.map(|index| mesh.base_positions[index]),
                                triangle.map(|index| mesh.alphas[index]),
                                work,
                            )
                        })
                        .transpose()?,
                })
            })
            .collect::<Result<_, EditError>>()?;
        Ok(Self {
            base,
            axes,
            source,
            has_raw_tags: info.triangle_tags.is_some(),
            has_secondary_surface,
            certify_surface,
            uniform_alpha,
            blend_mode,
        })
    }

    pub(super) fn map(
        &self,
        child: &DisplacementMesh,
        work: &mut Work,
    ) -> Result<Mapped, EditError> {
        let power = power(child)?;
        let count = 2 * (child.size - 1).pow(2);
        work.consume(
            BASE_WORK * child.base_positions.len()
                + (TRIANGLE_WORK + usize::from(self.certify_surface) * 16 * FIELD_WORK) * count
                + AABB_WORK * self.source.len(),
        )
        .map_err(invalid)?;
        for &point in &child.base_positions {
            if !self.base.contains(point)? {
                return Err(invalid(
                    "Terrain triangle labels must remain on their original base plane",
                ));
            }
        }
        if let Some(alpha) = self.uniform_alpha {
            work.consume(BASE_WORK * child.alphas.len())
                .map_err(invalid)?;
            if child.alphas.iter().any(|&value| value != alpha) {
                return Err(invalid(
                    "Terrain output changed its constant source paint field",
                ));
            }
        }
        let bounds = projected_bounds(&child.base_positions, self.axes);
        let candidates = self
            .source
            .iter()
            .filter(|source| bounds_overlap(bounds, source.projected.bounds))
            .collect::<Vec<_>>();
        work.consume(AABB_WORK * count * candidates.len())
            .map_err(invalid)?;
        let mut labels = Vec::with_capacity(count);
        let mut blend_error = TerrainBlendError::default();
        // The caller proves complete child coverage inside the retained source region.
        for triangle in child.triangles() {
            let projected =
                Projected::new(triangle.map(|index| child.base_positions[index]), self.axes)?;
            let surface = self
                .certify_surface
                .then(|| {
                    PlanarField::triangle(
                        triangle.map(|index| child.base_positions[index]),
                        triangle.map(|index| child.positions[index]),
                    )
                })
                .transpose()?;
            let paint = (self.certify_surface
                && self.uniform_alpha.is_none()
                && self.blend_mode == TerrainBlendMode::Exact)
                .then(|| {
                    PaintField::triangle(
                        triangle.map(|index| child.base_positions[index]),
                        triangle.map(|index| child.alphas[index]),
                        work,
                    )
                })
                .transpose()?;
            let mut label = None;
            for source in &candidates {
                if !projected.overlaps(&source.projected, self.axes, work)? {
                    continue;
                }
                if let Some(source_surface) = &source.surface {
                    work.consume(FIELD_WORK).map_err(invalid)?;
                    let surface = surface.as_ref().ok_or_else(|| {
                        invalid("Terrain triangle mapping lost its surface field")
                    })?;
                    if !source_surface.matches(surface)? {
                        return Err(invalid(
                            "Terrain output triangle crosses an original surface crease",
                        ));
                    }
                }
                if let Some(source_paint) = &source.paint {
                    if self.blend_mode != TerrainBlendMode::Exact {
                        blend_error.merge(source_paint.rounding_error(
                            projected.points,
                            triangle.map(|index| child.alphas[index]),
                            self.blend_mode,
                            work,
                        )?)?;
                    } else {
                        let paint = paint.as_ref().ok_or_else(|| {
                            invalid("Terrain triangle mapping lost its paint field")
                        })?;
                        if !source_paint.matches(paint, work)? {
                            return Err(invalid(
                                "Terrain output triangle changed an original raw or native packed paint field",
                            ));
                        }
                    }
                }
                if label.is_some_and(|label| label != source.label) {
                    return Err(invalid(
                        "Flat terrain output triangle crosses different source flags or collision-material classes",
                    ));
                }
                label = Some(source.label);
            }
            labels.push(label.ok_or_else(|| {
                invalid("Flat terrain output triangle has no positive-area source label")
            })?);
        }
        let tags = self
            .has_raw_tags
            .then(|| {
                labels
                    .chunks(2 * (child.size - 1))
                    .map(|row| {
                        row.iter()
                            .map(|label| {
                                label.raw.map(i32::from).ok_or_else(|| {
                                    invalid("Terrain source label lost its explicit VMF tags")
                                })
                            })
                            .collect()
                    })
                    .collect::<Result<_, _>>()
            })
            .transpose()?;
        Ok(Mapped {
            tags,
            blend_error,
            power,
            base: child.base_positions.clone(),
            positions: self.certify_surface.then(|| child.positions.clone()),
            alphas: self.certify_surface.then(|| child.alphas.clone()),
            labels,
            has_secondary_surface: self.has_secondary_surface,
        })
    }
}

pub(super) struct Mapped {
    pub(super) tags: Option<Vec<Vec<i32>>>,
    pub(super) blend_error: TerrainBlendError,
    power: u32,
    base: Vec<DVec3>,
    positions: Option<Vec<DVec3>>,
    alphas: Option<Vec<f64>>,
    labels: Vec<Label>,
    has_secondary_surface: bool,
}

impl Mapped {
    pub(super) fn verify(
        &self,
        info: &DispInfo,
        child: &DisplacementMesh,
        work: &mut Work,
    ) -> Result<(), EditError> {
        if power(child)? != self.power {
            return Err(invalid("Terrain mapped triangle label power changed"));
        }
        work.consume(BASE_WORK * self.base.len()).map_err(invalid)?;
        if child.base_positions.len() != self.base.len()
            || child
                .base_positions
                .iter()
                .zip(&self.base)
                .any(|(&actual, &expected)| !same(actual, expected))
        {
            return Err(invalid("Terrain mapped triangle label geometry changed"));
        }
        if let Some(positions) = &self.positions {
            work.consume(BASE_WORK * positions.len()).map_err(invalid)?;
            if child.positions.len() != positions.len()
                || child
                    .positions
                    .iter()
                    .zip(positions)
                    .any(|(&actual, &expected)| !same(actual, expected))
            {
                return Err(invalid("Terrain mapped triangle surface changed"));
            }
        }
        if let Some(alphas) = &self.alphas {
            work.consume(BASE_WORK * alphas.len()).map_err(invalid)?;
            if child.alphas.len() != alphas.len()
                || child
                    .alphas
                    .iter()
                    .zip(alphas)
                    .any(|(actual, expected)| actual.to_bits() != expected.to_bits())
            {
                return Err(invalid("Terrain mapped triangle paint changed"));
            }
        }
        let actual = read_labels(info, child, self.has_secondary_surface, work)?;
        if actual != self.labels {
            return Err(invalid(
                "Flat terrain child changed its mapped VMF tags, native flags or collision-material class",
            ));
        }
        Ok(())
    }
}
