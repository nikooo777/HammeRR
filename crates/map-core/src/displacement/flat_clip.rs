use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use source_formats::{
    bsp,
    vmf::{DispInfo, Side, Solid},
};

use super::{
    DisplacementMesh,
    grid_clip::{CUT_EPSILON, Context, Work},
    native, neighbors, smoothing, triangles,
};
use crate::clip::{
    Keep, TerrainBlendMode, TerrainCutPlane, TerrainMode, TerrainPlan, TerrainTexture,
};
use crate::surface::FaceId;
use crate::{BrushGeometry, Document, EditError, Face, ObjectId, Plane};

pub(crate) mod cells;
mod editing;
mod embedded;
mod field;
pub(crate) mod fragments;
mod labels;
mod lod_proof;
mod mask;
pub(crate) mod network;
mod paint;
mod polygon;
mod subtraction;
mod triangulate;
mod volume;
mod window;

pub(crate) use mask::TriangleMask;

pub(crate) fn terrain_cut_plane(
    solid: &Solid,
    face: &Face,
    source: FaceId,
    work: &mut Work,
) -> Result<TerrainCutPlane, EditError> {
    volume::cut_plane(solid, face, source, work)
}

pub(crate) fn opposite_support(
    first: &TerrainCutPlane,
    second: &TerrainCutPlane,
    work: &mut Work,
) -> Result<bool, EditError> {
    volume::opposite_support(first, second, work)
}

pub(crate) fn on_plane(
    profiles: &[Vec<DVec3>],
    plane: &TerrainCutPlane,
    work: &mut Work,
) -> Result<bool, EditError> {
    for points in profiles {
        if !volume::on_plane(points, plane, work)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn points_on_plane(
    points: &[DVec3],
    plane: &TerrainCutPlane,
    work: &mut Work,
) -> Result<bool, EditError> {
    volume::on_plane(points, plane, work)
}

pub(crate) fn certify_source_coverage(
    mesh: &DisplacementMesh,
    profiles: &[Vec<DVec3>],
    triangles: &[[usize; 3]],
    children: &[[DVec3; 4]],
    volumes: &[Vec<TerrainCutPlane>],
    work: &mut Work,
) -> Result<(), EditError> {
    let (base, _) = labels::projection(mesh, work)?;
    let axes = base.coverage_axes();
    let facets = crate::clip::terrain_union_facets(volumes, work)?;
    let mut checked = Vec::new();
    for positions in profiles {
        work.consume((checked.len() + 1) * positions.len())
            .map_err(invalid)?;
        if checked.contains(&positions) {
            continue;
        }
        for triangle in triangles {
            if !volume::covered(
                volume::Coverage {
                    base: triangle.map(|index| mesh.base_positions[index]),
                    points: triangle.map(|index| positions[index]),
                    children,
                    axes,
                    volumes,
                    facets: &facets,
                    padding: 0.0,
                },
                work,
            )? {
                return Err(invalid(
                    "Terrain subtraction lost original native geometry outside the cutter union",
                ));
            }
        }
        checked.push(positions);
    }
    Ok(())
}

pub(crate) fn certify_triangle_exclusion(
    positions: &[Vec<DVec3>],
    triangles: &[[usize; 3]],
    volumes: &[Vec<TerrainCutPlane>],
    work: &mut Work,
) -> Result<(), EditError> {
    lod_proof::certify_triangle_exclusion(positions, triangles, volumes, work)
}

pub(crate) fn terrain_intersects(
    positions: &[Vec<DVec3>],
    triangles: &[[usize; 3]],
    volumes: &[Vec<TerrainCutPlane>],
    work: &mut Work,
) -> Result<bool, EditError> {
    lod_proof::terrain_intersects(positions, triangles, volumes, work)
}

use field::{BasePlane, PlanarField, ScalarField};
use labels::TriangleField;
use paint::PaintField;

const POWER: u32 = 2;
const SIZE: usize = (1 << POWER) + 1;
const VERTICES: usize = SIZE * SIZE;
const TRIANGLES: usize = (SIZE - 1) * (SIZE - 1) * 2;
const POSITION_WORK: usize = 256;
const NORMAL_SETUP_WORK: usize = 256;
const NORMAL_CELL_WORK: usize = 256;
const UV_WORK: usize = 1024;
const UV_VERTEX_WORK: usize = 128;
const DETAIL_UV_VERTEX_WORK: usize = 8;
const FIELD_WORK: usize = 64;
const CARRIER_EPSILON: f64 = 1e-8;

type Point = [u64; 3];
type Edges = BTreeMap<(Point, Point), usize>;

pub(crate) struct Request<'a> {
    pub plane: Plane,
    pub keep: Keep,
    pub material: &'a str,
    pub textures: Option<&'a BTreeMap<FaceId, TerrainTexture>>,
    pub blend_mode: TerrainBlendMode,
}

pub(crate) struct VolumeRequest<'a> {
    pub volumes: &'a [Vec<crate::clip::TerrainCutPlane>],
    pub material: &'a str,
    pub textures: Option<&'a BTreeMap<FaceId, TerrainTexture>>,
    pub blend_mode: TerrainBlendMode,
}

pub(crate) struct PartitionRequest<'a> {
    pub material: &'a str,
    pub textures: Option<&'a BTreeMap<FaceId, TerrainTexture>>,
    pub blend_mode: TerrainBlendMode,
}

pub(crate) struct WindowFields {
    source: FaceId,
    layout: Vec<window::Window>,
    mapped: Vec<labels::Mapped>,
}

impl WindowFields {
    fn layout(&self) -> &[window::Window] {
        &self.layout
    }

    pub(super) fn verify(
        &self,
        source: FaceId,
        children: &[(&DispInfo, &DisplacementMesh)],
        work: &mut Work,
    ) -> Result<(), EditError> {
        work.consume(1 + children.len()).map_err(invalid)?;
        if self.source != source
            || self.mapped.is_empty()
            || self.mapped.len() != children.len()
            || self.layout.len() != children.len()
        {
            return Err(invalid(
                "Native window field certificate lost its source or child count",
            ));
        }
        for (mapped, &(info, mesh)) in self.mapped.iter().zip(children) {
            mapped.verify(info, mesh, work)?;
        }
        Ok(())
    }
}

pub(crate) fn partition_counts(
    power: u32,
    mode: TerrainMode,
) -> Result<(usize, usize, usize), EditError> {
    if !(2..=4).contains(&power) {
        return Err(invalid(
            "Terrain neighbor retiling requires power 2, 3 or 4",
        ));
    }
    let multiplier = match mode {
        TerrainMode::Cells => 1,
        TerrainMode::Fragments => 4,
        _ => return Err(invalid("Whole-source retiling requires Cells or Fragments")),
    };
    let count = (1usize << power).pow(2) * multiplier;
    if count > crate::clip::MAX_TERRAIN_PATCHES
        || count
            .checked_mul(VERTICES)
            .is_none_or(|vertices| vertices > crate::clip::MAX_TERRAIN_VERTICES)
        || count
            .checked_mul(TRIANGLES)
            .is_none_or(|triangles| triangles > crate::clip::MAX_TERRAIN_TRIANGLES)
    {
        return Err(invalid(
            "Terrain neighbor retiling exceeds its patch, vertex or triangle limit",
        ));
    }
    Ok((count, count * VERTICES, count * TRIANGLES))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Exact {
    value: i128,
    exponent: i32,
}

fn invalid(message: impl Into<String>) -> EditError {
    EditError::Invalid(message.into())
}

fn numeric() -> EditError {
    invalid(
        "This terrain or cut sits at an angle or position that cannot be cut exactly. Cut terrain before rotating it",
    )
}

impl Exact {
    fn new(value: i128, exponent: i32) -> Self {
        if value == 0 {
            return Self {
                value: 0,
                exponent: 0,
            };
        }
        let shift = value.unsigned_abs().trailing_zeros();
        Self {
            value: value >> shift,
            exponent: exponent + shift as i32,
        }
    }

    fn float(value: f64) -> Result<Self, EditError> {
        if !value.is_finite() {
            return Err(numeric());
        }
        let bits = value.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let significand = bits & ((1 << 52) - 1);
        let significand = if exponent == 0 {
            significand
        } else {
            significand | (1 << 52)
        };
        let value = i128::from(significand) * if bits >> 63 == 0 { 1 } else { -1 };
        Ok(Self::new(
            value,
            if exponent == 0 {
                -1074
            } else {
                exponent - 1075
            },
        ))
    }

    fn add(self, other: Self) -> Result<Self, EditError> {
        if self.value == 0 {
            return Ok(other);
        }
        if other.value == 0 {
            return Ok(self);
        }
        let exponent = self.exponent.min(other.exponent);
        let scale = |value: Self| {
            let shift = u32::try_from(value.exponent - exponent).ok()?;
            let factor = 1i128.checked_shl(shift).filter(|factor| *factor > 0)?;
            value.value.checked_mul(factor)
        };
        let a = scale(self).ok_or_else(numeric)?;
        let b = scale(other).ok_or_else(numeric)?;
        Ok(Self::new(a.checked_add(b).ok_or_else(numeric)?, exponent))
    }

    fn sub(self, other: Self) -> Result<Self, EditError> {
        self.add(Self {
            value: other.value.checked_neg().ok_or_else(numeric)?,
            ..other
        })
    }

    fn mul(self, other: Self) -> Result<Self, EditError> {
        Ok(Self::new(
            self.value.checked_mul(other.value).ok_or_else(numeric)?,
            self.exponent + other.exponent,
        ))
    }

    fn div(self, other: Self) -> Result<Self, EditError> {
        if other.value == 0 || self.value.checked_rem(other.value) != Some(0) {
            return Err(numeric());
        }
        Ok(Self::new(
            self.value.checked_div(other.value).ok_or_else(numeric)?,
            self.exponent - other.exponent,
        ))
    }

    fn value(self) -> Result<f64, EditError> {
        let result = self.value as f64 * 2.0f64.powi(self.exponent);
        if Self::float(result)? != self {
            return Err(numeric());
        }
        Ok(result)
    }
}

fn key(point: DVec3) -> Point {
    point
        .to_array()
        .map(|value| if value == 0.0 { 0 } else { value.to_bits() })
}

fn same(a: DVec3, b: DVec3) -> bool {
    key(a) == key(b)
}

fn stored(point: DVec3) -> Result<DVec3, EditError> {
    if !point.is_finite() || !same(point, native::stored_vertex(point)) {
        return Err(invalid(
            "Flat terrain cage points must survive native compiler storage exactly",
        ));
    }
    Ok(point)
}

fn orient(a: DVec3, b: DVec3, c: DVec3, axes: [usize; 2]) -> Result<i128, EditError> {
    let [u, v] = axes;
    let x = Exact::float(b[u])?.sub(Exact::float(a[u])?)?;
    let y = Exact::float(b[v])?.sub(Exact::float(a[v])?)?;
    let z = Exact::float(c[u])?.sub(Exact::float(a[u])?)?;
    let w = Exact::float(c[v])?.sub(Exact::float(a[v])?)?;
    Ok(x.mul(w)?.sub(y.mul(z)?)?.value.signum())
}

fn convex(points: &[DVec3], axes: [usize; 2], sign: i128) -> Result<(), EditError> {
    for index in 0..points.len() {
        for other in 0..points.len() {
            if other == index || other == (index + 1) % points.len() {
                continue;
            }
            if orient(
                points[index],
                points[(index + 1) % points.len()],
                points[other],
                axes,
            )? != sign
            {
                return Err(invalid("Flat terrain polygons must remain strictly convex"));
            }
        }
    }
    Ok(())
}

struct Prepared<'a> {
    side: &'a Side,
    info: &'a DispInfo,
    face: &'a Face,
    mesh: DisplacementMesh,
    field: PlanarField,
    paint: PaintField,
    editing: editing::Editing,
    axes: [usize; 2],
    sign: i128,
    ring: [DVec3; 4],
    data: bsp::Displacements,
}

struct Admitted<'a> {
    side: &'a Side,
    info: &'a DispInfo,
    face: &'a Face,
    carrier_direction: DVec3,
    mesh: DisplacementMesh,
    data: bsp::Displacements,
    positions: Vec<Vec<DVec3>>,
    editing: editing::Editing,
}

struct BaseChart {
    axes: [usize; 2],
    sign: i128,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Original,
    Child,
}

fn data(
    face: &Face,
    mesh: &DisplacementMesh,
    power: u32,
) -> Result<(bsp::Displacements, [[f32; 3]; 4]), EditError> {
    let base: [DVec3; 4] = face
        .vertices
        .as_slice()
        .try_into()
        .map_err(|_| invalid("Terrain retiling requires a convex quad cage"))?;
    Ok((
        bsp::Displacements {
            infos: vec![bsp::DisplacementInfo {
                start: native::stored_vertex(mesh.base_positions[0])
                    .as_vec3()
                    .to_array(),
                power: power as i32,
                ..Default::default()
            }],
            vertices: native::vertices(mesh),
            triangles: Vec::new(),
        },
        base.map(|point| native::stored_vertex(point).as_vec3().to_array()),
    ))
}

fn reconstructed(
    data: &bsp::Displacements,
    base: [[f32; 3]; 4],
    work: &mut Work,
) -> Result<Vec<Vec<DVec3>>, EditError> {
    work.consume(5 * (POSITION_WORK + 32 * data.vertices.len()))
        .map_err(invalid)?;
    let mut result = Vec::with_capacity(5);
    for rounding in bsp::NativeDisplacementRounding::ALL {
        let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
        let positions = data
            .native_positions(0, base, profile)
            .map_err(|error| invalid(error.to_string()))?;
        result.push(
            positions
                .into_iter()
                .map(|point| DVec3::from_array(point.map(f64::from)))
                .collect(),
        );
    }
    result.push(
        data.positions(0, base)
            .map_err(|error| invalid(error.to_string()))?
            .into_iter()
            .map(|point| DVec3::from_array(point.map(f64::from)))
            .collect(),
    );
    Ok(result)
}

fn native_base(
    mesh: &mut DisplacementMesh,
    data: &bsp::Displacements,
    base: [[f32; 3]; 4],
    work: &mut Work,
) -> Result<(), EditError> {
    let mut base_data = data.clone();
    for vertex in &mut base_data.vertices {
        vertex.direction = [0.0; 3];
        vertex.distance = 0.0;
    }
    let profiles = reconstructed(&base_data, base, work)?;
    let count = mesh.base_positions.len();
    work.consume(profiles.len() * count).map_err(invalid)?;
    if profiles.iter().any(|points| {
        points.len() != count || points.iter().zip(&profiles[0]).any(|(&a, &b)| !same(a, b))
    }) {
        return Err(invalid(
            "This terrain's points would shift slightly when it is cut. Cut terrain before rotating it",
        ));
    }
    mesh.base_positions = profiles.into_iter().next().unwrap();
    Ok(())
}

fn certify_normals(
    data: &bsp::Displacements,
    profiles: &[Vec<DVec3>],
    work: &mut Work,
) -> Result<(), EditError> {
    certify_normal_profiles(data, profiles, None, work)
}

fn certify_local_normals(
    data: &bsp::Displacements,
    profiles: &[Vec<DVec3>],
    work: &mut Work,
) -> Result<(), EditError> {
    let _ = local_normal_support(data.infos[0], profiles, work)?;
    Ok(())
}

fn local_normal_support(
    info: bsp::DisplacementInfo,
    profiles: &[Vec<DVec3>],
    work: &mut Work,
) -> Result<Vec<[i8; 3]>, EditError> {
    let cells = info
        .grid_size()
        .map_err(|error| invalid(error.to_string()))?
        - 1;
    if profiles.len() != bsp::NativeDisplacementRounding::ALL.len() + 1 {
        return Err(invalid(
            "Terrain local normals require all native reconstruction profiles",
        ));
    }
    let mut common: Option<Vec<[i8; 3]>> = None;
    for (rounding, points) in bsp::NativeDisplacementRounding::ALL
        .into_iter()
        .zip(profiles)
    {
        work.consume(NORMAL_SETUP_WORK + NORMAL_CELL_WORK * cells * cells + 3 * points.len())
            .map_err(invalid)?;
        let positions = points
            .iter()
            .map(|point| point.as_vec3().to_array())
            .collect::<Vec<_>>();
        let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
        let support = info
            .certify_native_local_normal_inputs(&positions, profile)
            .map_err(|error| {
                invalid(format!(
                    "Terrain native local normal inputs cannot be certified: {error}"
                ))
            })?;
        if let Some(common) = &mut common {
            for (expected, actual) in common.iter_mut().zip(support) {
                *expected =
                    bsp::DisplacementInfo::intersect_native_normal_support(*expected, actual, 1)
                        .map_err(|error| invalid(error.to_string()))?;
            }
        } else {
            common = Some(support);
        }
    }
    let common =
        common.ok_or_else(|| invalid("Terrain local normals lost their native profiles"))?;
    if common.contains(&[0; 3]) {
        return Err(invalid(
            "Terrain local normal profiles have no common conditioned direction",
        ));
    }
    Ok(common)
}

fn certify_normal_profiles(
    data: &bsp::Displacements,
    profiles: &[Vec<DVec3>],
    axis: Option<usize>,
    work: &mut Work,
) -> Result<(), EditError> {
    certify_normal_info(data.infos[0], profiles, axis, work)
}

fn certify_normal_info(
    info: bsp::DisplacementInfo,
    profiles: &[Vec<DVec3>],
    axis: Option<usize>,
    work: &mut Work,
) -> Result<(), EditError> {
    let mut normal_inputs = BTreeSet::new();
    let cells = info
        .grid_size()
        .map_err(|error| invalid(error.to_string()))?
        - 1;
    for (rounding, points) in bsp::NativeDisplacementRounding::ALL
        .into_iter()
        .zip(profiles)
    {
        let positions = points
            .iter()
            .map(|point| point.as_vec3().to_array())
            .collect::<Vec<_>>();
        let identity = positions
            .iter()
            .map(|point| point.map(|value| if value == 0.0 { 0 } else { value.to_bits() }))
            .collect::<Vec<_>>();
        if normal_inputs.insert(identity) {
            work.consume(NORMAL_SETUP_WORK + NORMAL_CELL_WORK * cells * cells)
                .map_err(invalid)?;
            let profile = bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding };
            let result = if let Some(axis) = axis {
                info.certify_native_height_normal_inputs(&positions, axis, profile)
            } else {
                info.certify_native_normal_inputs(&positions, profile)
            };
            result.map_err(|error| {
                invalid(format!(
                    "Terrain native normal inputs cannot be certified: {error}"
                ))
            })?;
        }
    }
    Ok(())
}

struct NormalProjection {
    fields: [ScalarField; 2],
    axis: usize,
    sign: i128,
}

impl NormalProjection {
    fn new(
        base: [DVec3; 4],
        visible: [DVec3; 4],
        axis: usize,
        sign: i128,
    ) -> Result<Self, EditError> {
        let axes = [(axis + 1) % 3, (axis + 2) % 3];
        Ok(Self {
            fields: [
                ScalarField::new(base, visible.map(|point| point[axes[0]]))?,
                ScalarField::new(base, visible.map(|point| point[axes[1]]))?,
            ],
            axis,
            sign,
        })
    }

    fn matches(&self, other: &Self) -> Result<bool, EditError> {
        Ok(self.axis == other.axis
            && self.sign == other.sign
            && self.fields[0].matches(&other.fields[0])?
            && self.fields[1].matches(&other.fields[1])?)
    }
}

fn certify_projected_normals(
    info: bsp::DisplacementInfo,
    base: [DVec3; 4],
    profiles: &[Vec<DVec3>],
    work: &mut Work,
) -> Result<NormalProjection, EditError> {
    let size = info
        .grid_size()
        .map_err(|error| invalid(error.to_string()))?;
    let axis = BasePlane::new([base[0], base[1], base[2]])?.axis();
    let axes = [(axis + 1) % 3, (axis + 2) % 3];
    work.consume(FIELD_WORK * (21 + profiles.len()))
        .map_err(invalid)?;
    let sign = orient(base[0], base[1], base[2], axes)?;
    let points = profiles
        .last()
        .filter(|points| points.len() == size * size)
        .ok_or_else(|| invalid("Terrain normal projection requires a complete native grid"))?;
    let corners = [0, (size - 1) * size, size * size - 1, size - 1].map(|index| points[index]);
    let projection = NormalProjection::new(base, corners, axis, sign)?;
    if sign == 0 || orient(corners[0], corners[1], corners[2], axes)? != sign {
        return Err(invalid(
            "Noncoplanar flat terrain contacts require an orientation-preserving common projection",
        ));
    }
    for points in profiles {
        if points.len() != size * size || orient(points[0], points[size], points[1], axes)? != sign
        {
            return Err(invalid(
                "Noncoplanar flat terrain native normal projections must share one positive direction",
            ));
        }
    }
    certify_normal_info(info, profiles, Some(axis), work)?;
    Ok(projection)
}

fn admit<'a>(
    document: &Document,
    solid: &'a Solid,
    geometry: &'a BrushGeometry,
    plane: Plane,
    work: &mut Work,
) -> Result<Option<Admitted<'a>>, EditError> {
    let (source, base) = read_source(solid, geometry, work)?;
    let mut crossing = false;
    for positions in source
        .positions
        .iter()
        .chain(std::iter::once(&source.mesh.positions))
    {
        let mut front = false;
        let mut back = false;
        for &point in positions {
            let value = plane.distance_to(point);
            front |= value > CUT_EPSILON;
            back |= value < -CUT_EPSILON;
        }
        crossing |= front && back;
    }
    if !crossing {
        return Ok(None);
    }
    Ok(Some(check_source(document, solid, source, base, work)?))
}

fn admit_source<'a>(
    document: &Document,
    solid: &'a Solid,
    geometry: &'a BrushGeometry,
    work: &mut Work,
) -> Result<Admitted<'a>, EditError> {
    let (source, base) = read_source(solid, geometry, work)?;
    check_source(document, solid, source, base, work)
}

fn read_source<'a>(
    solid: &'a Solid,
    geometry: &'a BrushGeometry,
    work: &mut Work,
) -> Result<(Admitted<'a>, [[f32; 3]; 4]), EditError> {
    let displaced = solid
        .sides
        .iter()
        .enumerate()
        .filter(|(_, side)| side.displacement.is_some())
        .collect::<Vec<_>>();
    let [(index, side)] = displaced.as_slice() else {
        return Err(invalid(
            "Terrain retiling requires one displaced face per brush",
        ));
    };
    let face = geometry
        .faces
        .iter()
        .find(|face| face.side == *index)
        .ok_or_else(|| invalid("Terrain has no effective base face"))?;
    let info = side.displacement.as_ref().unwrap();
    let mesh = DisplacementMesh::build(face, info).map_err(|error| invalid(error.to_string()))?;
    let (data, base) = data(face, &mesh, info.power)?;
    let positions = reconstructed(&data, base, work)?;
    Ok((
        Admitted {
            side,
            info,
            face,
            carrier_direction: face.plane.normal,
            mesh,
            data,
            positions,
            editing: editing::Editing::default(),
        },
        base,
    ))
}

fn check_source<'a>(
    document: &Document,
    solid: &Solid,
    mut source: Admitted<'a>,
    base: [[f32; 3]; 4],
    work: &mut Work,
) -> Result<Admitted<'a>, EditError> {
    let info = source.info;
    let (owner, _) = crate::subobject::solid(document, solid.id)?;
    if let ObjectId::Entity(id) = owner
        && !document.entity(id).is_some_and(crate::brush::is_detail)
    {
        return Err(invalid(
            "Terrain retiling requires world or func_detail brushes",
        ));
    }
    native::checked_mesh(source.face, info).map_err(invalid)?;
    crate::subobject::fragments::admit_source(solid)?;
    smoothing::angle(info).map_err(invalid)?;
    native::validate_allowed_vertex_cache(info).map_err(invalid)?;
    if !info.extra.is_empty()
        || info.extra_properties.iter().any(|(key, _)| {
            !["smooth", "mintess", "uaxis", "vaxis"]
                .iter()
                .any(|known| key.eq_ignore_ascii_case(known))
        })
    {
        return Err(invalid("Terrain retiling cannot remap opaque payloads"));
    }
    let tags = triangles::native_tags(info, &source.mesh)?;
    work.consume(tags.len()).map_err(invalid)?;
    native_base(&mut source.mesh, &source.data, base, work)?;
    source.editing = editing::Editing::new(info, &source.mesh, work)?;
    Ok(source)
}

fn intrinsic_source(source: &Admitted<'_>, work: &mut Work) -> Result<BaseChart, EditError> {
    let (sheet, _) = intrinsic_sheet(&source.mesh, &source.positions, work)?;
    let mesh = &source.mesh;
    let cells = mesh.size - 1;
    let corners = [0, cells * mesh.size, mesh.size * mesh.size - 1, cells]
        .map(|index| mesh.base_positions[index]);
    work.consume(3 * FIELD_WORK * mesh.positions.len())
        .map_err(invalid)?;
    for row in 0..mesh.size {
        for column in 0..mesh.size {
            let weights = [
                (cells - row) * (cells - column),
                row * (cells - column),
                row * column,
                (cells - row) * column,
            ]
            .map(|weight| weight as i128);
            let base = weighted(&corners, &weights, (cells * cells) as i128)?;
            if !same(base, mesh.base_positions[row * mesh.size + column]) {
                return Err(invalid(
                    "Curved terrain sheets require an exact bilinear source base grid",
                ));
            }
        }
    }
    paint::validate_data(&source.mesh, &source.data, work)?;
    certify_local_normals(&source.data, &source.positions, work)?;
    Ok(sheet)
}

fn intrinsic_sheet(
    mesh: &DisplacementMesh,
    positions: &[Vec<DVec3>],
    work: &mut Work,
) -> Result<(BaseChart, embedded::Prepared), EditError> {
    if !matches!(mesh.size, 5 | 9 | 17)
        || mesh.base_positions.len() != mesh.size * mesh.size
        || mesh.positions.len() != mesh.base_positions.len()
        || positions.len() != bsp::NativeDisplacementRounding::ALL.len() + 1
        || positions
            .iter()
            .any(|points| points.len() != mesh.positions.len())
    {
        return Err(invalid(
            "Terrain embedded sheets require complete native grids and reconstruction profiles",
        ));
    }
    let cells = mesh.size - 1;
    let corners = [0, cells * mesh.size, mesh.size * mesh.size - 1, cells]
        .map(|index| mesh.base_positions[index]);
    work.consume(
        FIELD_WORK * (8 + 2 * mesh.positions.len()) + positions.len() * mesh.positions.len(),
    )
    .map_err(invalid)?;
    let plane = BasePlane::new([corners[0], corners[1], corners[2]])?;
    let axis = plane.axis();
    let axes = [(axis + 1) % 3, (axis + 2) % 3];
    let sign = orient(corners[0], corners[1], corners[2], axes)?;
    convex(&corners, axes, sign)?;
    for point in corners {
        stored(point)?;
    }
    for (index, &point) in mesh.positions.iter().enumerate() {
        if !point.is_finite()
            || !plane.contains(mesh.base_positions[index])?
            || positions.iter().any(|points| !same(points[index], point))
        {
            return Err(invalid(
                "This terrain's sculpted points would shift slightly when it is cut. Cut or remove parts before sculpting",
            ));
        }
    }
    work.consume(FIELD_WORK * 2 * cells * cells)
        .map_err(invalid)?;
    for triangle in mesh.triangles() {
        if orient(
            mesh.base_positions[triangle[0]],
            mesh.base_positions[triangle[1]],
            mesh.base_positions[triangle[2]],
            axes,
        )? != sign
        {
            return Err(invalid(
                "Terrain embedded BASE triangles must preserve their cage orientation",
            ));
        }
    }
    let indices = mesh.triangles().collect::<Vec<_>>();
    let mut base_cover = Region::new(&corners, axes, sign, None, None);
    base_cover.add(&mesh.base_positions, &indices, mesh.size, None, work)?;
    base_cover.finish()?;
    let embedded = embedded::source(mesh, work)?;
    Ok((BaseChart { axes, sign }, embedded))
}

fn prepare<'a>(
    document: &Document,
    solid: &'a Solid,
    geometry: &'a BrushGeometry,
    plane: Plane,
    work: &mut Work,
) -> Result<Option<Prepared<'a>>, EditError> {
    let Some(source) = admit(document, solid, geometry, plane, work)? else {
        return Ok(None);
    };
    prepare_affine(source, work).map(Some)
}

pub(crate) fn compact_sheet(
    mesh: &DisplacementMesh,
    info: &DispInfo,
    uniform_labels: bool,
    has_secondary_surface: bool,
) -> Result<bool, EditError> {
    if labels::power(mesh)? != info.power {
        return Err(invalid(
            "Terrain classification needs the source grid power",
        ));
    }
    let work = &mut Work::default();
    let (_, uniform) = embedded::first_field(mesh, work)?;
    if !uniform {
        return Ok(false);
    }
    if uniform_labels && !labels::uniform(info, mesh, has_secondary_surface, work)? {
        return Ok(false);
    }
    if mesh.alphas.iter().all(|&value| value == mesh.alphas[0]) {
        return Ok(true);
    }
    let field = |indices: [usize; 3], work: &mut Work| {
        PaintField::triangle(
            indices.map(|i| mesh.base_positions[i]),
            indices.map(|i| mesh.alphas[i]),
            work,
        )
    };
    let mut triangles = mesh.triangles();
    let first = field(triangles.next().unwrap(), work)?;
    for indices in triangles {
        if !first.matches(&field(indices, work)?, work)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn prepare_affine<'a>(source: Admitted<'a>, work: &mut Work) -> Result<Prepared<'a>, EditError> {
    let Admitted {
        side,
        info,
        face,
        carrier_direction: _,
        mesh,
        data,
        positions,
        editing,
    } = source;
    let indices = [
        0,
        (mesh.size - 1) * mesh.size,
        mesh.size * mesh.size - 1,
        mesh.size - 1,
    ];
    work.consume(FIELD_WORK * (2 * mesh.positions.len() + 16))
        .map_err(invalid)?;
    let corners = indices.map(|index| mesh.base_positions[index]);
    let field = PlanarField::new(corners, indices.map(|index| mesh.positions[index]))?;
    let base_axis = field.axis();
    let base_axes = [(base_axis + 1) % 3, (base_axis + 2) % 3];
    let base_sign = orient(corners[0], corners[1], corners[2], base_axes)?;
    if base_sign == 0 {
        return Err(invalid("Flat terrain cage is collapsed"));
    }
    convex(&corners, base_axes, base_sign)?;
    for point in corners {
        stored(point)?;
    }
    for (index, &point) in mesh.positions.iter().enumerate() {
        let expected = field.position(mesh.base_positions[index])?;
        if !same(field.base_position(point)?, mesh.base_positions[index])
            || !same(point, expected)
            || positions
                .iter()
                .any(|positions| !same(positions[index], expected))
        {
            return Err(invalid(
                "Flat terrain native, compiler and authored positions must agree exactly on one affine planar sheet",
            ));
        }
    }
    let paint = PaintField::new(corners, indices.map(|index| mesh.alphas[index]), work)?;
    paint.certify(&mesh, &data, work)?;
    let world_axis = field.world_axis();
    let axes = [(world_axis + 1) % 3, (world_axis + 2) % 3];
    let world = indices.map(|index| mesh.positions[index]);
    let sign = orient(world[0], world[1], world[2], axes)?;
    if sign == 0 {
        return Err(invalid("Flat terrain visible sheet is collapsed"));
    }
    for [a, b, c] in mesh.triangles() {
        if orient(
            mesh.positions[a],
            mesh.positions[b],
            mesh.positions[c],
            axes,
        )? != sign
        {
            return Err(invalid(
                "Flat terrain source triangles must have positive orientation",
            ));
        }
    }
    certify_normals(&data, &positions, work)?;
    let mut ring = [DVec3::ZERO; 4];
    for (point, base) in ring.iter_mut().zip(corners) {
        *point = field.position(base)?;
    }
    Ok(Prepared {
        side,
        info,
        face,
        mesh,
        field,
        paint,
        editing,
        axes,
        sign,
        ring,
        data,
    })
}

pub(crate) fn texture_face(
    document: &Document,
    solid: &Solid,
    geometry: &BrushGeometry,
    plane: Plane,
    work: &mut Work,
) -> Result<Option<FaceId>, EditError> {
    Ok(
        prepare(document, solid, geometry, plane, work)?.map(|source| FaceId {
            solid: solid.id,
            side: source.side.id,
        }),
    )
}

fn polygon(mut result: Vec<DVec3>, axes: [usize; 2]) -> Result<Vec<DVec3>, EditError> {
    loop {
        let remove = (0..result.len())
            .find(|&index| same(result[index], result[(index + 1) % result.len()]));
        if let Some(index) = remove {
            result.remove(index);
        } else {
            break;
        }
    }
    loop {
        let mut remove = None;
        for index in 0..result.len() {
            if orient(
                result[(index + result.len() - 1) % result.len()],
                result[index],
                result[(index + 1) % result.len()],
                axes,
            )? == 0
            {
                remove = Some(index);
                break;
            }
        }
        if let Some(index) = remove {
            result.remove(index);
        } else {
            break;
        }
    }
    if !(3..=5).contains(&result.len()) {
        return Err(invalid(
            "Flat terrain cut requires a convex three-to-five-corner retained polygon",
        ));
    }
    Ok(result)
}

fn split(
    source: &Prepared<'_>,
    plane: Plane,
    work: &mut Work,
) -> Result<[Vec<DVec3>; 2], EditError> {
    split_ring(&source.ring, &source.field, source.axes, plane, work)
}

fn split_ring(
    ring: &[DVec3],
    field: &PlanarField,
    axes: [usize; 2],
    plane: Plane,
    work: &mut Work,
) -> Result<[Vec<DVec3>; 2], EditError> {
    if !(3..=5).contains(&ring.len()) {
        return Err(invalid(
            "Terrain cuts require a three-to-five-corner source ring",
        ));
    }
    work.consume(3 * ring.len() * FIELD_WORK).map_err(invalid)?;
    let classify = |point| {
        let distance = plane.distance_to(point);
        if distance > CUT_EPSILON {
            1
        } else if distance < -CUT_EPSILON {
            -1
        } else {
            0
        }
    };
    let mut result: [Vec<DVec3>; 2] = std::array::from_fn(|_| Vec::new());
    let mut cut = Vec::new();
    for index in 0..ring.len() {
        let a = ring[index];
        let b = ring[(index + 1) % ring.len()];
        let first = classify(a);
        let second = classify(b);
        if first <= 0 {
            result[0].push(a);
        }
        if first >= 0 {
            result[1].push(a);
        }
        if first == 0 {
            cut.push(a);
        }
        if first * second == -1 {
            let (a, b) = if key(a) <= key(b) { (a, b) } else { (b, a) };
            let da = plane.distance_to(a);
            let db = plane.distance_to(b);
            let parameter = da / (da - db);
            if !parameter.is_finite() || !(0.0..1.0).contains(&parameter) || parameter == 0.0 {
                return Err(numeric());
            }
            let base_a = field.base_position(a)?;
            let base_b = field.base_position(b)?;
            let base = stored(native::stored_vertex(base_a.lerp(base_b, parameter)))?;
            let point = field.position(base)?;
            if !on_segment(point, a, b, axes)? || plane.distance_to(point).abs() > CUT_EPSILON {
                return Err(invalid(
                    "Flat terrain cut endpoints must survive native storage on their original edges within Source cut-plane precision",
                ));
            }
            result[0].push(point);
            result[1].push(point);
            cut.push(point);
        }
    }
    cut.sort_by_key(|&point| key(point));
    cut.dedup_by(|a, b| same(*a, *b));
    let [a, b] = cut.as_slice() else {
        return Err(invalid(
            "Flat terrain cut requires one shared segment at Source cut-plane precision",
        ));
    };
    let mut back_side = None;
    for &point in ring {
        let side = orient(*a, *b, point, axes)?;
        match classify(point) {
            0 if side != 0 => {
                return Err(invalid(
                    "Flat terrain cut cannot preserve one exact shared cut segment",
                ));
            }
            -1 if side != 0 => {
                back_side = Some(side);
            }
            -1 => {
                return Err(invalid(
                    "Flat terrain cut moved a retained source corner onto its boundary",
                ));
            }
            _ => {}
        }
    }
    let back_side = back_side.ok_or_else(numeric)?;
    for &point in ring {
        let side = orient(*a, *b, point, axes)?;
        let classification = classify(point);
        if classification < 0 && side != back_side || classification > 0 && side != -back_side {
            return Err(invalid(
                "Flat terrain stored cut segment does not preserve the requested source-side separation",
            ));
        }
    }
    let [back, front] = result;
    Ok([polygon(back, axes)?, polygon(front, axes)?])
}

fn weighted(points: &[DVec3], weights: &[i128], denominator: i128) -> Result<DVec3, EditError> {
    let mut result = DVec3::ZERO;
    for axis in 0..3 {
        let mut value = Exact::new(0, 0);
        for (&point, &weight) in points.iter().zip(weights) {
            value = value.add(Exact::float(point[axis])?.mul(Exact::new(weight, 0))?)?;
        }
        result[axis] = value.div(Exact::new(denominator, 0))?.value()?;
    }
    Ok(result)
}

fn quads(
    ring: &[DVec3],
    axes: [usize; 2],
    sign: i128,
    fan_quad: bool,
) -> Result<Vec<[DVec3; 4]>, EditError> {
    convex(ring, axes, sign)?;
    if !fan_quad && let Ok(quad) = <[DVec3; 4]>::try_from(ring) {
        return Ok(vec![quad]);
    }
    let (weights, denominator): (&[i128], i128) = match ring.len() {
        3 => (&[3, 3, 2], 8),
        4 => (&[1, 1, 1, 1], 4),
        5 => (&[2, 2, 2, 1, 1], 8),
        _ => unreachable!(),
    };
    let center = weighted(ring, weights, denominator)?;
    let mut result = Vec::new();
    for index in 0..ring.len() {
        let next = weighted(&[ring[index], ring[(index + 1) % ring.len()]], &[1, 1], 2)?;
        let previous = weighted(
            &[ring[(index + ring.len() - 1) % ring.len()], ring[index]],
            &[1, 1],
            2,
        )?;
        let quad = [ring[index], next, center, previous];
        convex(&quad, axes, sign)?;
        result.push(quad);
    }
    Ok(result)
}

fn uv(
    data: &bsp::Displacements,
    face: &Face,
    vertices: usize,
    texture: TerrainTexture,
    work: &mut Work,
) -> Result<(), EditError> {
    let base: [DVec3; 4] = face.vertices.as_slice().try_into().unwrap();
    let base = base.map(|point| native::stored_vertex(point).as_vec3().to_array());
    for rounding in bsp::NativeDisplacementRounding::ALL {
        work.consume(UV_WORK + UV_VERTEX_WORK * vertices)
            .map_err(invalid)?;
        let coordinates = data
            .native_affine_texture_coordinates(
                0,
                base,
                texture.texture_vecs,
                texture.mapping_size,
                bsp::NativeDisplacementProfile::CssLinux64Build25338318 { rounding },
            )
            .map_err(|error| {
                invalid(format!(
                    "Flat terrain native affine UV cannot be certified: {error}"
                ))
            })?;
        if let Some(scale) = texture.detail_scale {
            if !scale.is_normal() || scale <= 0.0 {
                return Err(invalid(
                    "Flat terrain detail scale must be positive and normal",
                ));
            }
            work.consume(DETAIL_UV_VERTEX_WORK * coordinates.len())
                .map_err(invalid)?;
            let scale = Exact::float(f64::from(scale))?;
            for coordinate in coordinates.into_iter().flatten() {
                let product = Exact::float(f64::from(coordinate))?.mul(scale)?.value()?;
                let encoded = product as f32;
                if !encoded.is_finite() || encoded.is_subnormal() || f64::from(encoded) != product {
                    return Err(invalid(
                        "Flat terrain detail UV scaling must remain exact at every native vertex",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn carrier_base(
    solid: &Solid,
    side: &Side,
    direction: DVec3,
    quad: [DVec3; 4],
    material: &str,
    editing: &editing::Editing,
    work: &mut Work,
) -> Result<(Solid, DisplacementMesh), EditError> {
    carrier_grid(
        solid,
        side,
        direction,
        CarrierGrid {
            corners: quad,
            power: POWER,
        },
        material,
        editing,
        work,
    )
}

struct CarrierGrid {
    corners: [DVec3; 4],
    power: u32,
}

fn prism_axis(solid: &Solid, face: &Face) -> Option<usize> {
    if solid.sides.len() != 6 {
        return None;
    }
    let [a, b, c] = solid.sides[face.side].plane.0;
    let axis = (0..3).find(|&i| a[i] == b[i] && b[i] == c[i])?;
    solid
        .sides
        .iter()
        .any(|side| {
            let [p, q, r] = side.plane.0;
            p[axis] == q[axis]
                && q[axis] == r[axis]
                && face.plane.distance_to(p) < -crate::plane::ON_EPSILON
                && Plane::from_points(side.plane.0)
                    .is_some_and(|plane| plane.normal == -face.plane.normal)
        })
        .then_some(axis)
}

fn wall_points(quad: [DVec3; 4], edge: usize, normal: DVec3) -> [DVec3; 3] {
    let a = quad[edge];
    [quad[(edge + 1) % 4], a, a - normal]
}

fn carrier_corners(solid: &Solid, face: &Face) -> Option<(usize, [DVec3; 4])> {
    let axis = prism_axis(solid, face)?;
    let raw = <[DVec3; 4]>::try_from(face.vertices.as_slice()).ok()?;
    let quad = raw.map(native::stored_vertex);
    let normal = face.plane.normal;
    let height = solid.sides[face.side].plane.0[0][axis];
    // Each corner must be an authored endpoint on both incident walls and the surface.
    if (0..4).any(|i| {
        quad[i][axis] != height
            || !raw[i].abs_diff_eq(quad[i], CARRIER_EPSILON)
            || !solid
                .sides
                .iter()
                .any(|side| side.plane.0 == wall_points(quad, i, normal))
    }) {
        return None;
    }
    let axes = [(axis + 1) % 3, (axis + 2) % 3];
    convex(&quad, axes, -normal[axis] as i128).ok()?;
    Some((axis, quad))
}

fn exact_slope_corners(solid: &Solid, face: &Face) -> Option<([DVec3; 4], [[bool; 4]; 6])> {
    let raw = <[DVec3; 4]>::try_from(face.vertices.as_slice()).ok()?;
    let quad = raw.map(native::stored_vertex);
    if raw == quad
        || raw
            .iter()
            .zip(quad)
            .any(|(a, b)| !a.abs_diff_eq(b, CARRIER_EPSILON))
    {
        return None;
    }
    let axes = crate::plane::tangent_axes(face.plane.normal.abs().max_position());
    let sign = orient(quad[0], quad[1], quad[2], axes).ok()?;
    if sign == 0 {
        return None;
    }
    convex(&quad, axes, sign).ok()?;
    // An exact edge must lie on the original base and a supporting wall.
    let mut supported = [false; 4];
    let mut contacts = [[false; 4]; 6];
    for (index, (side, on)) in solid.sides.iter().zip(&mut contacts).enumerate() {
        let plane = BasePlane::new(side.plane.0).ok()?;
        for (i, point) in quad.into_iter().enumerate() {
            match plane.inward_sign(point).ok()? {
                0 => on[i] = true,
                1 if index != face.side => (),
                _ => return None,
            }
        }
        if index != face.side && !on.iter().all(|&hit| hit) {
            for i in 0..4 {
                supported[i] |= on[i] && on[(i + 1) % 4];
            }
        }
    }
    supported
        .into_iter()
        .all(|hit| hit)
        .then_some((quad, contacts))
}

pub(crate) fn recover_carrier_corners(solid: &Solid, faces: &mut [Face]) {
    if solid.sides.len() != 6 {
        return;
    }
    for i in 0..faces.len() {
        if solid.sides[faces[i].side].displacement.is_none() {
            continue;
        }
        if !DVec3::AXES.contains(&faces[i].plane.normal.abs()) {
            if let Some((quad, contacts)) = exact_slope_corners(solid, &faces[i]) {
                for face in faces.iter_mut() {
                    for point in &mut face.vertices {
                        for (target, on) in quad.into_iter().zip(contacts[face.side]) {
                            if on && point.abs_diff_eq(target, CARRIER_EPSILON) {
                                *point = target;
                                break;
                            }
                        }
                    }
                }
            }
            continue;
        }
        let Some((axis, quad)) = carrier_corners(solid, &faces[i]) else {
            continue;
        };
        faces[i].vertices.copy_from_slice(&quad);
        for point in faces.iter_mut().flat_map(|face| &mut face.vertices) {
            let mut projected = *point;
            projected[axis] = quad[0][axis];
            let mut endpoint = native::stored_vertex(projected);
            if quad.contains(&endpoint) && projected.abs_diff_eq(endpoint, CARRIER_EPSILON) {
                endpoint[axis] = point[axis];
                *point = endpoint;
            }
        }
    }
}

fn carrier_walls(
    part: &Solid,
    face: &Face,
    quad: [DVec3; 4],
    caps: [Option<source_formats::vmf::Plane>; 4],
) -> Option<[usize; 4]> {
    let axis = prism_axis(part, face)?;
    let height = part.sides[face.side].plane.0[0][axis];
    if quad.iter().any(|p| {
        p[axis] != height
            || !face
                .vertices
                .iter()
                .any(|v| v.abs_diff_eq(*p, CARRIER_EPSILON))
    }) {
        return None;
    }
    let mut walls = [0; 4];
    for (i, wall) in walls.iter_mut().enumerate() {
        let points = wall_points(quad, i, face.plane.normal);
        let plane = Plane::from_points(points)?;
        let support = BasePlane::new(points).ok()?;
        *wall = part.sides.iter().position(|side| {
            Plane::from_points(side.plane.0).is_some_and(|old| {
                old.normal.abs_diff_eq(plane.normal, CARRIER_EPSILON)
                    && (old.dist - plane.dist).abs() <= CARRIER_EPSILON
            }) && match caps[i] {
                Some(cap) => side.plane == cap,
                None => matches!(
                    BasePlane::new(side.plane.0).and_then(|old| support.matches(&old)),
                    Ok(true)
                ),
            }
        })?;
    }
    Some(walls)
}

fn carrier_grid(
    solid: &Solid,
    side: &Side,
    direction: DVec3,
    grid: CarrierGrid,
    material: &str,
    editing: &editing::Editing,
    work: &mut Work,
) -> Result<(Solid, DisplacementMesh), EditError> {
    let CarrierGrid {
        corners: quad,
        power,
    } = grid;
    if !(2..=4).contains(&power) {
        return Err(invalid("Terrain carrier power must be 2, 3 or 4"));
    }
    let center = weighted(&quad, &[1, 1, 1, 1], 4)?;
    let mut part = solid.clone();
    let mut caps = [None; 4];
    for (edge, cap) in caps.iter_mut().enumerate() {
        let a = quad[edge];
        let b = quad[(edge + 1) % 4];
        let normal = (b - a)
            .cross(direction)
            .try_normalize()
            .ok_or_else(numeric)?;
        let mut plane = Plane {
            normal,
            dist: normal.dot(a),
        };
        if plane.distance_to(center) > 0.0 {
            plane.normal = -plane.normal;
            plane.dist = -plane.dist;
        }
        let shape = BrushGeometry::from_solid(&part).map_err(|error| invalid(error.to_string()))?;
        if shape
            .faces
            .iter()
            .flat_map(|face| &face.vertices)
            .any(|&point| plane.distance_to(point) > CARRIER_EPSILON)
        {
            part = crate::clip::half(&part, plane, material)?;
            *cap = part.sides.last().map(|side| side.plane);
        }
    }
    let index = part
        .sides
        .iter()
        .position(|candidate| candidate.id == side.id)
        .ok_or_else(|| invalid("Terrain carrier lost its source surface"))?;
    let geometry = BrushGeometry::from_solid(&part).map_err(|error| invalid(error.to_string()))?;
    let face = geometry
        .faces
        .iter()
        .find(|face| face.side == index)
        .ok_or_else(numeric)?;
    if face.vertices.len() != 4
        || face.vertices.iter().any(|&point| {
            !quad
                .iter()
                .any(|&target| same(native::stored_vertex(point), target))
        })
    {
        return Err(invalid(
            "Terrain carrier cannot preserve its exact planned quad",
        ));
    }
    if let Some(walls) = carrier_walls(&part, face, quad, caps) {
        for (i, wall) in walls.into_iter().enumerate() {
            part.sides[wall].plane.0 = wall_points(quad, i, face.plane.normal);
        }
    }
    crate::brush::refresh_precise(&mut part, true)?;
    part.sides[index]
        .set_precise_vertices(&quad)
        .map_err(|error| invalid(error.to_string()))?;
    crate::brush::validate_precise(&part)?;
    let mut info = side.displacement.as_ref().unwrap().clone();
    native::reset_allowed_vertex_cache(&mut info).map_err(invalid)?;
    info.power = power;
    info.start_position = quad[0];
    info.elevation = 0.0;
    info.normals = None;
    info.distances = None;
    info.offsets = None;
    info.offset_normals = None;
    info.alphas = None;
    info.triangle_tags = None;
    let geometry = BrushGeometry::from_solid(&part).map_err(|error| invalid(error.to_string()))?;
    let face = geometry
        .faces
        .iter()
        .find(|face| face.side == index)
        .ok_or_else(numeric)?;
    let mut base_mesh =
        DisplacementMesh::build(face, &info).map_err(|error| invalid(error.to_string()))?;
    if editing.enabled() {
        let (base_data, base) = data(face, &base_mesh, power)?;
        let authored = base_mesh.base_positions.clone();
        native_base(&mut base_mesh, &base_data, base, work)?;
        if authored
            .iter()
            .zip(&base_mesh.base_positions)
            .any(|(&authored, &native)| !same(authored, native))
        {
            return Err(invalid(
                "Retiled editing fields require matching authored and native base samples",
            ));
        }
    }
    let editing_positions = editing.apply(&mut info, &base_mesh, work)?;
    let mesh = DisplacementMesh::build(face, &info).map_err(|error| invalid(error.to_string()))?;
    if editing_positions.is_some_and(|positions| {
        positions
            .iter()
            .zip(&mesh.positions)
            .any(|(&native, &authored)| !same(native, authored))
    }) {
        return Err(invalid(
            "Retiled native editing components changed their authored positions",
        ));
    }
    part.sides[index].displacement = Some(info);
    Ok((part, mesh))
}

fn carrier(
    solid: &Solid,
    source: &Prepared<'_>,
    quad: [DVec3; 4],
    material: &str,
    work: &mut Work,
) -> Result<Solid, EditError> {
    carrier_field(
        solid,
        source.side,
        source.face.plane.normal,
        quad,
        &source.field,
        &source.paint,
        &source.editing,
        material,
        TerrainBlendMode::Exact,
        work,
    )
}

#[allow(clippy::too_many_arguments)]
fn carrier_field(
    solid: &Solid,
    side: &Side,
    direction: DVec3,
    quad: [DVec3; 4],
    field: &PlanarField,
    paint: &PaintField,
    editing: &editing::Editing,
    material: &str,
    blend_mode: TerrainBlendMode,
    work: &mut Work,
) -> Result<Solid, EditError> {
    let (mut part, mesh) = carrier_base(solid, side, direction, quad, material, editing, work)?;
    let source_info = side.displacement.as_ref().unwrap();
    let info = part
        .sides
        .iter_mut()
        .find(|candidate| candidate.id == side.id)
        .unwrap()
        .displacement
        .as_mut()
        .unwrap();
    work.consume(
        FIELD_WORK * mesh.base_positions.len() * (1 + usize::from(source_info.alphas.is_some())),
    )
    .map_err(invalid)?;
    if !editing.enabled() {
        info.offsets = Some(
            mesh.base_positions
                .chunks(SIZE)
                .map(|row| row.iter().map(|&base| field.offset(base)).collect())
                .collect::<Result<_, _>>()?,
        );
    }
    info.alphas = source_info
        .alphas
        .as_ref()
        .map(|_| {
            mesh.base_positions
                .chunks(SIZE)
                .map(|row| {
                    row.iter()
                        .map(|&base| paint.sample_alpha(base, blend_mode))
                        .collect()
                })
                .collect::<Result<_, _>>()
        })
        .transpose()?;
    Ok(part)
}

fn edge(edges: &mut Edges, a: DVec3, b: DVec3) -> Result<(), EditError> {
    let (a, b) = (key(a), key(b));
    if a == b {
        return Err(invalid("Flat terrain certificate found a collapsed edge"));
    }
    if let Some(count) = edges.get_mut(&(b, a)) {
        *count -= 1;
        if *count == 0 {
            edges.remove(&(b, a));
        }
    } else {
        *edges.entry((a, b)).or_default() += 1;
    }
    Ok(())
}

struct Child {
    base: [DVec3; 4],
    base_positions: Vec<DVec3>,
    positions: Vec<DVec3>,
}

impl Child {
    fn info(&self) -> Result<bsp::DisplacementInfo, EditError> {
        let power = (2..=4)
            .find(|&power| self.base_positions.len() == ((1usize << power) + 1).pow(2))
            .ok_or_else(|| invalid("Terrain child requires a complete power 2, 3 or 4 grid"))?;
        if self.positions.len() != self.base_positions.len() {
            return Err(invalid(
                "Terrain child base and visible grids differ in size",
            ));
        }
        Ok(bsp::DisplacementInfo {
            power,
            ..Default::default()
        })
    }
}

fn on_segment(point: DVec3, a: DVec3, b: DVec3, axes: [usize; 2]) -> Result<bool, EditError> {
    polygon::on_segment(point, [a, b], axes)
}

fn region(
    ring: &[DVec3],
    children: &[Child],
    axes: [usize; 2],
    sign: i128,
    plane: Plane,
    field: Option<&PlanarField>,
    work: &mut Work,
) -> Result<(), EditError> {
    region_checked(ring, children, axes, sign, Some(plane), field, work)
}

fn region_base(
    ring: &[DVec3],
    children: &[Child],
    axes: [usize; 2],
    sign: i128,
    work: &mut Work,
) -> Result<(), EditError> {
    let mut proof = Region::new(ring, axes, sign, None, None);
    for child in children {
        let info = child.info()?;
        let indices = info
            .triangle_indices()
            .map_err(|error| invalid(error.to_string()))?;
        let size = info
            .grid_size()
            .map_err(|error| invalid(error.to_string()))?;
        proof.add(&child.base_positions, &indices, size, None, work)?;
    }
    proof.finish()
}

fn region_checked(
    ring: &[DVec3],
    children: &[Child],
    axes: [usize; 2],
    sign: i128,
    plane: Option<Plane>,
    field: Option<&PlanarField>,
    work: &mut Work,
) -> Result<(), EditError> {
    let indices = bsp::DisplacementInfo {
        power: POWER as i32,
        ..Default::default()
    }
    .triangle_indices()
    .map_err(|error| invalid(error.to_string()))?;
    let mut proof = Region::new(ring, axes, sign, plane, field);
    for child in children {
        proof.add(&child.positions, &indices, SIZE, None, work)?;
    }
    proof.finish()
}

struct Region<'a> {
    ring: &'a [DVec3],
    axes: [usize; 2],
    sign: i128,
    plane: Option<Plane>,
    field: Option<&'a PlanarField>,
    actual: Edges,
    boundary: Edges,
}

impl<'a> Region<'a> {
    fn new(
        ring: &'a [DVec3],
        axes: [usize; 2],
        sign: i128,
        plane: Option<Plane>,
        field: Option<&'a PlanarField>,
    ) -> Self {
        Self {
            ring,
            axes,
            sign,
            plane,
            field,
            actual: Edges::new(),
            boundary: Edges::new(),
        }
    }

    fn add(
        &mut self,
        positions: &[DVec3],
        indices: &[[usize; 3]],
        size: usize,
        active: Option<&[bool]>,
        work: &mut Work,
    ) -> Result<(), EditError> {
        work.consume(indices.len() + positions.len() * (self.ring.len() + FIELD_WORK))
            .map_err(invalid)?;
        if !matches!(size, 5 | 9 | 17)
            || positions.len() != size * size
            || active.is_some_and(|active| active.len() != positions.len())
            || indices
                .iter()
                .flatten()
                .any(|&index| index >= positions.len())
        {
            return Err(invalid(
                "Terrain region requires complete bounded grids and triangle indices",
            ));
        }
        for &point in positions {
            if self
                .plane
                .is_some_and(|plane| plane.distance_to(point) > CUT_EPSILON)
            {
                return Err(invalid(
                    "Flat terrain native triangles cross the retained cut-plane precision",
                ));
            }
            if let Some(field) = self.field {
                let _ = field.base_position(point)?;
            }
            for index in 0..self.ring.len() {
                let value = orient(
                    self.ring[index],
                    self.ring[(index + 1) % self.ring.len()],
                    point,
                    self.axes,
                )?;
                if value != 0 && value != self.sign {
                    return Err(invalid(
                        "Flat terrain triangle lies outside its retained polygon",
                    ));
                }
            }
        }
        for triangle in indices {
            let points = triangle.map(|index| positions[index]);
            if orient(points[0], points[1], points[2], self.axes)? != self.sign {
                return Err(invalid(
                    "Flat terrain native triangles must have positive orientation",
                ));
            }
            for index in 0..3 {
                edge(&mut self.actual, points[index], points[(index + 1) % 3])?;
            }
        }
        for side in 0..4 {
            let border = neighbors::edge_indices(size, side).map_err(invalid)?;
            let points = border
                .iter()
                .filter(|&&index| active.is_none_or(|active| active[index]))
                .map(|&index| positions[index])
                .collect::<Vec<_>>();
            if points.len() < 2 {
                return Err(invalid("Terrain region lost an active native border"));
            }
            let mut boundary_edge = None;
            for index in 0..self.ring.len() {
                let a = self.ring[index];
                let b = self.ring[(index + 1) % self.ring.len()];
                if on_segment(points[0], a, b, self.axes)?
                    && on_segment(*points.last().unwrap(), a, b, self.axes)?
                {
                    boundary_edge = Some([a, b]);
                    break;
                }
            }
            let Some([a, b]) = boundary_edge else {
                continue;
            };
            for &point in &points {
                if !on_segment(point, a, b, self.axes)? {
                    return Err(invalid(
                        "Flat terrain retained boundary does not lie on its exact polygon edges",
                    ));
                }
            }
            for pair in points.windows(2) {
                edge(&mut self.boundary, pair[0], pair[1])?;
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(), EditError> {
        if self.actual != self.boundary || self.boundary.values().any(|count| *count != 1) {
            return Err(invalid(
                "Flat terrain triangles do not have the exact oriented retained boundary and internal seams",
            ));
        }
        Ok(())
    }
}

fn connections(children: &[Child], work: &mut Work) -> Result<(), EditError> {
    work.consume(4 * children.len()).map_err(invalid)?;
    let grids = children
        .iter()
        .map(|child| {
            Ok(neighbors::SurfaceGrid {
                power: child.info()?.power as u32,
                corners: child.base,
                positions: &child.positions,
            })
        })
        .collect::<Result<Vec<_>, EditError>>()?;
    let found = neighbors::find(&grids, &mut |amount| work.consume(amount)).map_err(invalid)?;
    if found.ambiguous != 0 || found.mismatched != 0 || found.unequal_power != 0 {
        return Err(invalid(
            "Flat terrain output has ambiguous or mismatched native full edges",
        ));
    }
    for pair in &found.pairs {
        for (a, b) in neighbors::common_edge_indices(
            grids[pair.first].power,
            pair.first_edge,
            grids[pair.second].power,
            pair.second_edge,
        )
        .map_err(invalid)?
        {
            if !same(
                children[pair.first].positions[a],
                children[pair.second].positions[b],
            ) {
                return Err(invalid("Flat terrain native shared-edge samples differ"));
            }
        }
    }
    let _ = neighbors::native_connections(&grids, &found.pairs, &mut |amount| work.consume(amount))
        .map_err(invalid)?;
    let (lod, _) = super::lod::prepare(&grids, &found.pairs, &mut |amount| work.consume(amount))
        .map_err(invalid)?;
    if lod.iter().any(Option::is_some) {
        return Err(invalid(
            "Flat terrain output cannot require native LOD coarsening",
        ));
    }
    Ok(())
}

fn window_connections(children: &[Child], work: &mut Work) -> Result<(), EditError> {
    work.consume(4 * children.len()).map_err(invalid)?;
    let grids = children
        .iter()
        .map(|child| {
            Ok(neighbors::SurfaceGrid {
                power: child.info()?.power as u32,
                corners: child.base,
                positions: &child.positions,
            })
        })
        .collect::<Result<Vec<_>, EditError>>()?;
    let found =
        neighbors::find_spans(&grids, &mut |amount| work.consume(amount)).map_err(invalid)?;
    if found.ambiguous != 0 || found.mismatched != 0 {
        return Err(invalid(
            "Terrain windows have ambiguous or mismatched native full/half edges",
        ));
    }
    for pair in &found.pairs {
        let first = &grids[pair.first];
        let second = &grids[pair.second];
        for (a, b) in neighbors::common_span_indices(
            (first.power, pair.first_edge, pair.first_span),
            (second.power, pair.second_edge, pair.second_span),
        )
        .map_err(invalid)?
        {
            work.consume(1).map_err(invalid)?;
            if !same(first.positions[a], second.positions[b]) {
                return Err(invalid(
                    "Terrain window authored shared-span samples differ",
                ));
            }
        }
    }
    let _ = neighbors::native_connections(&grids, &found.pairs, &mut |amount| work.consume(amount))
        .map_err(invalid)?;
    Ok(())
}

pub(crate) fn plan(
    document: &Document,
    solid: &Solid,
    geometry: &BrushGeometry,
    request: Request<'_>,
    context: &mut Context<'_>,
) -> Result<Option<TerrainPlan>, EditError> {
    let work = &mut context.work;
    let Some(source) = prepare(document, solid, geometry, request.plane, work)? else {
        return Ok(None);
    };
    let polygons = split(&source, request.plane, work)?;
    let fan_quad = request.keep == Keep::Both
        && matches!([polygons[0].len(), polygons[1].len()], [3, 4] | [4, 3]);
    let mut regions = Vec::new();
    for back in [true, false] {
        if matches!(
            (request.keep, back),
            (Keep::Back, false) | (Keep::Front, true)
        ) {
            continue;
        }
        let plane = if back {
            request.plane
        } else {
            Plane {
                normal: -request.plane.normal,
                dist: -request.plane.dist,
            }
        };
        regions.push(FlatRegion {
            ring: &polygons[usize::from(!back)],
            plane: Some(plane),
            fan_quad,
        });
    }
    materialize(
        solid,
        &source,
        &regions,
        PartitionRequest {
            material: request.material,
            textures: request.textures,
            blend_mode: request.blend_mode,
        },
        work,
        false,
    )
    .map(Some)
}

pub(crate) fn partition(
    document: &Document,
    solid: &Solid,
    geometry: &BrushGeometry,
    request: PartitionRequest<'_>,
    context: &mut Context<'_>,
) -> Result<TerrainPlan, EditError> {
    let work = &mut context.work;
    let admitted = admit_source(document, solid, geometry, work)?;
    let source = prepare_affine(admitted, work)?;
    materialize(
        solid,
        &source,
        &[FlatRegion {
            ring: &source.ring,
            plane: None,
            fan_quad: true,
        }],
        request,
        work,
        false,
    )
}

struct FlatRegion<'a> {
    ring: &'a [DVec3],
    plane: Option<Plane>,
    fan_quad: bool,
}

fn materialize(
    solid: &Solid,
    source: &Prepared<'_>,
    regions: &[FlatRegion<'_>],
    request: PartitionRequest<'_>,
    work: &mut Work,
    native_spans: bool,
) -> Result<TerrainPlan, EditError> {
    let identity = FaceId {
        solid: solid.id,
        side: source.side.id,
    };
    let texture = request.textures.and_then(|textures| textures.get(&identity)).copied()
        .ok_or_else(|| invalid("Flat terrain clipping requires guarded native texture projection and mapping dimensions"))?;
    let labels = TriangleField::new(
        source.info,
        &source.mesh,
        texture.has_secondary_surface,
        work,
    )?;
    uv(
        &source.data,
        source.face,
        source.mesh.positions.len(),
        texture,
        work,
    )?;
    let mut parts = Vec::new();
    let mut children = Vec::new();
    for FlatRegion {
        ring,
        plane,
        fan_quad,
    } in regions
    {
        let first = children.len();
        for quad in quads(ring, source.axes, source.sign, *fan_quad)? {
            work.consume(FIELD_WORK * quad.len()).map_err(invalid)?;
            let mut base = [DVec3::ZERO; 4];
            for (output, point) in base.iter_mut().zip(quad) {
                *output = stored(source.field.base_position(point)?)?;
            }
            let mut part = carrier(solid, source, base, request.material, work)?;
            let shape =
                BrushGeometry::from_solid(&part).map_err(|error| invalid(error.to_string()))?;
            let side_index = part
                .sides
                .iter()
                .position(|side| side.id == source.side.id)
                .unwrap();
            let face = shape
                .faces
                .iter()
                .find(|face| face.side == side_index)
                .ok_or_else(numeric)?;
            let info = part.sides[side_index].displacement.as_ref().unwrap();
            let (_, mesh) = native::checked_mesh(face, info).map_err(invalid)?;
            let corners = [0, (SIZE - 1) * SIZE, VERTICES - 1, SIZE - 1]
                .map(|index| mesh.base_positions[index]);
            if corners.iter().zip(base).any(|(&a, b)| !same(a, b)) {
                return Err(invalid(
                    "Flat terrain child orientation differs from its planned quad",
                ));
            }
            let (data, stored_base) = data(face, &mesh, POWER)?;
            let positions = reconstructed(&data, stored_base, work)?;
            work.consume(2 * FIELD_WORK * mesh.positions.len())
                .map_err(invalid)?;
            for (index, &point) in mesh.positions.iter().enumerate() {
                if !same(
                    source.field.base_position(point)?,
                    mesh.base_positions[index],
                ) || !same(point, source.field.position(mesh.base_positions[index])?)
                    || positions
                        .iter()
                        .any(|positions| !same(positions[index], point))
                {
                    return Err(invalid(
                        "Flat terrain child native, compiler and analytic positions differ",
                    ));
                }
            }
            source.paint.certify(&mesh, &data, work)?;
            let mapped = labels.map(&mesh, work)?;
            let info = part.sides[side_index].displacement.as_mut().unwrap();
            info.triangle_tags = mapped.tags.clone();
            mapped.verify(info, &mesh, work)?;
            certify_normals(&data, &positions, work)?;
            uv(&data, face, mesh.positions.len(), texture, work)?;
            children.push(Child {
                base,
                base_positions: mesh.base_positions,
                positions: mesh.positions,
            });
            parts.push(part);
        }
        region_checked(
            ring,
            &children[first..],
            source.axes,
            source.sign,
            *plane,
            Some(&source.field),
            work,
        )?;
    }
    if native_spans {
        window_connections(&children, work)?;
    } else {
        connections(&children, work)?;
    }
    Ok(TerrainPlan {
        vertices: parts.len() * VERTICES,
        triangles: parts.len() * TRIANGLES,
        parts,
        source: identity,
        source_power: source.info.power,
        output_power: Some(POWER),
        children: None,
        window_fields: None,
        blend_error: None,
    })
}

pub(crate) fn subtract(
    document: &Document,
    solid: &Solid,
    geometry: &BrushGeometry,
    request: VolumeRequest<'_>,
    context: &mut Context<'_>,
) -> Result<Option<crate::clip::TerrainVolumePlan>, EditError> {
    let work = &mut context.work;
    let source = prepare_affine(admit_source(document, solid, geometry, work)?, work)?;
    let last = source.mesh.size - 1;
    let indices = [
        0,
        last * source.mesh.size,
        source.mesh.size * source.mesh.size - 1,
        last,
    ];
    let base = indices.map(|index| source.mesh.base_positions[index]);
    let world = indices.map(|index| source.mesh.positions[index]);
    let patches = [subtraction::Patch {
        base: [base[0], base[1], base[2]],
        world: [world[0], world[1], world[2]],
        ring: base.to_vec(),
    }];
    let Some(polygons) = subtraction::plan(
        &patches,
        subtraction::Operation::Subtract(request.volumes),
        work,
    )?
    else {
        return Ok(None);
    };
    let mut rings = Vec::new();
    let mut count = 0usize;
    for polygon in polygons {
        let base_axis = source.field.axis();
        let base_axes = [(base_axis + 1) % 3, (base_axis + 2) % 3];
        let quad = if polygon.conformed {
            native_quarter_quad(&polygon.ring, base_axes, work)?
        } else {
            None
        };
        let conformed = polygon.conformed && quad.is_none();
        let base_ring = quad.map_or(polygon.ring, |quad| quad.to_vec());
        let ring = base_ring
            .into_iter()
            .map(|point| source.field.position(point))
            .collect::<Result<Vec<_>, _>>()?;
        let regions = if conformed || ring.len() > 5 {
            subtraction::triangles(&ring, source.axes, work)?
        } else {
            vec![ring]
        };
        for ring in regions {
            count = count
                .checked_add(if ring.len() == 4 { 1 } else { ring.len() })
                .ok_or_else(numeric)?;
            if count > crate::clip::MAX_TERRAIN_PATCHES {
                return Err(invalid("Terrain volume retiling exceeds its patch limit"));
            }
            rings.push(ring);
        }
    }
    let regions = rings
        .iter()
        .map(|ring| FlatRegion {
            ring,
            plane: None,
            fan_quad: false,
        })
        .collect::<Vec<_>>();
    let plan = materialize(
        solid,
        &source,
        &regions,
        PartitionRequest {
            material: request.material,
            textures: request.textures,
            blend_mode: request.blend_mode,
        },
        work,
        true,
    )?;
    let carriers = volume_carriers(&plan.parts, request.volumes, work)?;
    Ok(Some(crate::clip::TerrainVolumePlan { plan, carriers }))
}

fn native_quarter_quad(
    ring: &[DVec3],
    axes: [usize; 2],
    work: &mut Work,
) -> Result<Option<[DVec3; 4]>, EditError> {
    work.consume(FIELD_WORK * ring.len() * 13)
        .map_err(invalid)?;
    let mut corners = Vec::new();
    for index in 0..ring.len() {
        if orient(
            ring[(index + ring.len() - 1) % ring.len()],
            ring[index],
            ring[(index + 1) % ring.len()],
            axes,
        )? != 0
        {
            corners.push(ring[index]);
        }
    }
    let Ok(quad) = <[DVec3; 4]>::try_from(corners) else {
        return Ok(None);
    };
    for &point in ring {
        if quad.iter().any(|&corner| same(point, corner)) {
            continue;
        }
        let mut matched = false;
        for edge in 0..quad.len() {
            for step in 1..4 {
                let slot = weighted(
                    &[quad[edge], quad[(edge + 1) % quad.len()]],
                    &[4 - step, step],
                    4,
                )?;
                if same(point, slot) {
                    matched = true;
                    break;
                }
            }
            if matched {
                break;
            }
        }
        if !matched {
            return Ok(None);
        }
    }
    Ok(Some(quad))
}

fn volume_carriers(
    parts: &[Solid],
    volumes: &[Vec<crate::clip::TerrainCutPlane>],
    work: &mut Work,
) -> Result<BTreeMap<(usize, usize), FaceId>, EditError> {
    let mut footprints = volumes
        .iter()
        .map(|cuts| (None, cuts.clone()))
        .collect::<Vec<_>>();
    for facet in crate::clip::terrain_union_facets(volumes, work)? {
        let cuts = facet.bounds;
        footprints.push((Some(facet.plane), cuts));
    }
    let mut cages = Vec::new();
    let mut shapes = Vec::new();
    for part in parts {
        let shape = BrushGeometry::from_solid(part).map_err(|error| invalid(error.to_string()))?;
        let face = shape
            .faces
            .iter()
            .find(|face| part.sides[face.side].displacement.is_some())
            .ok_or_else(|| invalid("Terrain volume child lost its displaced face"))?;
        let (_, mesh) =
            native::checked_mesh(face, part.sides[face.side].displacement.as_ref().unwrap())
                .map_err(invalid)?;
        let last = mesh.size - 1;
        let indices = [0, last * mesh.size, mesh.size * mesh.size - 1, last];
        cages.push((
            indices.map(|index| mesh.base_positions[index]),
            indices.map(|index| mesh.positions[index]),
        ));
        shapes.push(shape);
    }
    let mut result = BTreeMap::new();
    for (part_index, part) in parts.iter().enumerate() {
        let (base, world) = cages[part_index];
        let axis = BasePlane::new([base[0], base[1], base[2]])?.axis();
        let axes = [(axis + 1) % 3, (axis + 2) % 3];
        for edge in 0..4 {
            let a = base[edge];
            let b = base[(edge + 1) % 4];
            work.consume(polygon::SEGMENT_WORK * 4 * cages.len())
                .map_err(invalid)?;
            let coordinate = axes
                .into_iter()
                .find(|&axis| a[axis] != b[axis])
                .ok_or_else(numeric)?;
            let start = a[coordinate].min(b[coordinate]);
            let end = a[coordinate].max(b[coordinate]);
            let mut shared = Vec::new();
            for (other_index, (other, _)) in cages.iter().enumerate() {
                if part_index == other_index {
                    continue;
                }
                for other_edge in 0..4 {
                    let c = other[other_edge];
                    let d = other[(other_edge + 1) % 4];
                    if orient(a, b, c, axes)? != 0 || orient(a, b, d, axes)? != 0 {
                        continue;
                    }
                    let low = start.max(c[coordinate].min(d[coordinate]));
                    let high = end.min(c[coordinate].max(d[coordinate]));
                    if low < high {
                        shared.push([low, high]);
                    }
                }
            }
            work.consume(shared.len() * shared.len()).map_err(invalid)?;
            shared.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut covered = start;
            let mut exposed = Vec::new();
            for interval in shared {
                if interval[0] > covered {
                    exposed.push([covered, interval[0]]);
                }
                covered = covered.max(interval[1]);
            }
            if covered < end {
                exposed.push([covered, end]);
            }
            if exposed.is_empty() {
                continue;
            }
            let endpoints = [world[edge], world[(edge + 1) % 4]];
            let mut donor = None;
            for (support, cuts) in &footprints {
                if let Some(support) = support {
                    if !volume::on_plane(&world, support, work)? {
                        continue;
                    }
                } else {
                    let mut tangent = false;
                    for cut in cuts {
                        if volume::on_plane(&world, cut, work)? {
                            tangent = true;
                            break;
                        }
                    }
                    if tangent {
                        continue;
                    }
                }
                if !volume_edge_span(
                    endpoints,
                    cuts,
                    &exposed,
                    [a[coordinate], b[coordinate]],
                    work,
                )? {
                    continue;
                }
                for cut in cuts {
                    if !endpoints
                        .iter()
                        .all(|&point| cut.plane.distance_to(point).abs() <= CUT_EPSILON)
                    {
                        continue;
                    }
                    work.consume(FIELD_WORK * world.len()).map_err(invalid)?;
                    let mut outside = false;
                    for &point in &world {
                        outside |= volume::distance(point, cut)?.value > 0;
                    }
                    if outside {
                        donor = Some(cut.donor()?);
                        break;
                    }
                }
                if donor.is_some() {
                    break;
                }
            }
            let Some(donor) = donor else {
                continue;
            };
            for face in &shapes[part_index].faces {
                let side = &part.sides[face.side];
                if side.id != 0 || side.displacement.is_some() {
                    continue;
                }
                if [a, b].iter().all(|&point| {
                    face.vertices
                        .iter()
                        .any(|&candidate| same(native::stored_vertex(candidate), point))
                }) {
                    result.insert((part_index, face.side), donor);
                }
            }
        }
    }
    Ok(result)
}

fn volume_edge_span(
    endpoints: [DVec3; 2],
    cuts: &[crate::clip::TerrainCutPlane],
    exposed: &[[f64; 2]],
    coordinates: [f64; 2],
    work: &mut Work,
) -> Result<bool, EditError> {
    work.consume(FIELD_WORK * cuts.len() * 2).map_err(invalid)?;
    let zero = Exact::new(0, 0);
    let one = Exact::new(1, 0);
    let mut low = [zero, one];
    let mut high = [one, one];
    for cut in cuts {
        let a = volume::distance(endpoints[0], cut)?;
        let b = volume::distance(endpoints[1], cut)?;
        if a.value > 0 && b.value > 0 {
            return Ok(false);
        }
        if a.value <= 0 && b.value <= 0 {
            continue;
        }
        let mut denominator = a.sub(b)?;
        let mut numerator = a;
        if denominator.value < 0 {
            let negative = Exact::new(-1, 0);
            numerator = numerator.mul(negative)?;
            denominator = denominator.mul(negative)?;
        }
        let reduced = volume::reduce([numerator, zero, denominator], work)?;
        let point = [reduced[0], reduced[2]];
        if a.value > 0 {
            if point[0].mul(low[1])?.sub(low[0].mul(point[1])?)?.value > 0 {
                low = point;
            }
        } else if point[0].mul(high[1])?.sub(high[0].mul(point[1])?)?.value < 0 {
            high = point;
        }
        if low[0].mul(high[1])?.sub(high[0].mul(low[1])?)?.value >= 0 {
            return Ok(false);
        }
    }
    for gap in exposed {
        let mut bounds = Vec::new();
        for coordinate in gap {
            let mut numerator = Exact::float(*coordinate)?.sub(Exact::float(coordinates[0])?)?;
            let mut denominator =
                Exact::float(coordinates[1])?.sub(Exact::float(coordinates[0])?)?;
            if denominator.value < 0 {
                let negative = Exact::new(-1, 0);
                numerator = numerator.mul(negative)?;
                denominator = denominator.mul(negative)?;
            }
            let point = volume::reduce([numerator, zero, denominator], work)?;
            bounds.push([point[0], point[2]]);
        }
        if coordinates[0] > coordinates[1] {
            bounds.swap(0, 1);
        }
        let mut first = low;
        let mut last = high;
        if bounds[0][0]
            .mul(first[1])?
            .sub(first[0].mul(bounds[0][1])?)?
            .value
            > 0
        {
            first = bounds[0];
        }
        if bounds[1][0]
            .mul(last[1])?
            .sub(last[0].mul(bounds[1][1])?)?
            .value
            < 0
        {
            last = bounds[1];
        }
        if first[0].mul(last[1])?.sub(last[0].mul(first[1])?)?.value < 0 {
            return Ok(true);
        }
    }
    Ok(false)
}
