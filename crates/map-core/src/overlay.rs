use std::{cell::LazyCell, collections::BTreeSet};

use glam::{DVec2, DVec3};
use source_formats::{
    bsp,
    gamefs::asset_relative,
    vmf::{Entity, Vmf, format_number, format_vec3, parse_vec3},
};

use crate::{
    BrushGeometry, EditError, ObjectId, Transaction, checks::SOURCE_COORDINATE_LIMIT,
    displacement::surface, edit, plane::ON_EPSILON, surface::FaceId,
};

mod placement;
mod terrain;
pub mod water;

pub use placement::{Placement, create_placed, place};

const BASIS_TOLERANCE: f64 = 0.01;
const QUAD_AREA_EPSILON: f64 = 1e-8;
const COPLANAR_NORMAL_TOLERANCE: f64 = 1e-10;

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub material: String,
    pub targetname: Option<String>,
    pub render_order: u16,
    pub u: [f32; 2],
    pub v: [f32; 2],
    pub fade_min: f32,
    pub fade_max: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            material: String::new(),
            targetname: None,
            render_order: 0,
            u: [0.0, 1.0],
            v: [0.0, 1.0],
            fade_min: -1.0,
            fade_max: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    pub options: Options,
    pub sides: Vec<u32>,
    pub basis_origin: [f64; 3],
    pub basis_normal: [f64; 3],
    pub basis_u: [f64; 3],
    pub basis_v: [f64; 3],
    pub uv_points: [[f64; 3]; 4],
}

impl Definition {
    pub fn corners(&self) -> [[f64; 3]; 4] {
        let origin = DVec3::from_array(self.basis_origin);
        let u = DVec3::from_array(self.basis_u);
        let v = DVec3::from_array(self.basis_v);
        self.uv_points
            .map(|point| (origin + u * point[0] + v * point[1]).to_array())
    }

    /// Source culls overlays whose corners run counterclockwise as seen from the front.
    pub fn front_facing(self) -> Self {
        if self.runs_clockwise() {
            self
        } else {
            self.with_reversed_corners()
        }
    }

    fn upright(self) -> Self {
        if self.runs_clockwise() {
            self.with_reversed_corners()
        } else {
            self
        }
    }

    fn runs_clockwise(&self) -> bool {
        let [a, b, c, _] = self.corners().map(DVec3::from_array);
        (b - a)
            .cross(c - a)
            .dot(DVec3::from_array(self.basis_normal))
            <= 0.0
    }

    fn with_reversed_corners(mut self) -> Self {
        self.uv_points.swap(0, 1);
        self.uv_points.swap(2, 3);
        self.options.v.swap(0, 1);
        self
    }

    pub fn covers(&self, side: u32, point: DVec3) -> bool {
        let offset = point - DVec3::from_array(self.basis_origin);
        let spot = DVec2::new(
            offset.dot(DVec3::from_array(self.basis_u)),
            offset.dot(DVec3::from_array(self.basis_v)),
        );
        let corners = self
            .uv_points
            .map(|corner| DVec2::new(corner[0], corner[1]));
        let turns: [f64; 4] = std::array::from_fn(|index| {
            (corners[(index + 1) % 4] - corners[index]).perp_dot(spot - corners[index])
        });
        self.sides.contains(&side)
            && (turns.iter().all(|turn| *turn >= 0.0) || turns.iter().all(|turn| *turn <= 0.0))
    }

    pub fn fade_squared(&self) -> Result<[f32; 2], String> {
        Ok([
            fade(self.options.fade_min, "fademindist")?,
            fade(self.options.fade_max, "fademaxdist")?,
        ])
    }

    pub fn validate(&self) -> Result<(), String> {
        let normal = native_vector(self.basis_normal, "BasisNormal")?;
        let u = native_vector(self.basis_u, "BasisU")?;
        let v = native_vector(self.basis_v, "BasisV")?;
        if [normal, u, v]
            .iter()
            .any(|axis| (axis.length_squared() - 1.0).abs() > BASIS_TOLERANCE)
            || normal
                .dot(u)
                .abs()
                .max(normal.dot(v).abs())
                .max(u.dot(v).abs())
                > BASIS_TOLERANCE
        {
            return Err(
                "Overlay BasisNormal, BasisU and BasisV must form perpendicular unit axes".into(),
            );
        }
        let origin = native_vector(self.basis_origin, "BasisOrigin")?;
        let mut points = [[0.0f32; 2]; 4];
        for (index, point) in self.uv_points.iter().enumerate() {
            let uv = native_vector(*point, &format!("uv{index}"))?;
            let world = origin + u * uv.x + v * uv.y;
            if world.abs().max_element() > SOURCE_COORDINATE_LIMIT {
                return Err(format!(
                    "Overlay projected corners must fit ±{SOURCE_COORDINATE_LIMIT} units"
                ));
            }
            points[index] = [uv.x as f32, uv.y as f32];
        }
        if origin.abs().max_element() > SOURCE_COORDINATE_LIMIT {
            return Err(format!(
                "Overlay BasisOrigin must fit ±{SOURCE_COORDINATE_LIMIT} units"
            ));
        }
        let mut turn = 0.0f64;
        for index in 0..4 {
            let [a, b, c] = [index, (index + 1) % 4, (index + 2) % 4].map(|index| points[index]);
            let cross = (f64::from(b[0]) - f64::from(a[0])) * (f64::from(c[1]) - f64::from(b[1]))
                - (f64::from(b[1]) - f64::from(a[1])) * (f64::from(c[0]) - f64::from(b[0]));
            if cross.abs() < QUAD_AREA_EPSILON || (turn != 0.0 && cross.signum() != turn.signum()) {
                return Err(
                    "Overlay uv0–uv3 must form a nondegenerate convex quadrilateral in perimeter order"
                        .into(),
                );
            }
            turn = cross;
        }
        for (key, value) in [
            ("StartU", self.options.u[0]),
            ("EndU", self.options.u[1]),
            ("StartV", self.options.v[0]),
            ("EndV", self.options.v[1]),
        ] {
            native_number(value, key)?;
        }
        if self.options.u[0] == self.options.u[1] || self.options.v[0] == self.options.v[1] {
            return Err("Overlay U/V start and end must differ".into());
        }
        if self.options.render_order > 3 {
            return Err("Overlay RenderOrder must be an integer from 0 to 3".into());
        }
        self.fade_squared()?;
        let sides = self.sides.iter().copied().collect::<BTreeSet<_>>();
        side_budget(sides.len())?;
        if sides.is_empty() {
            return Err("Overlay requires at least one visible source side in sides".into());
        }
        material(&self.options.material)?;
        if self
            .options
            .targetname
            .as_ref()
            .is_some_and(|name| name.contains(['"', '\0']))
        {
            return Err("Overlay targetname cannot contain quotes or NUL".into());
        }
        Ok(())
    }
}

fn native_number(value: f32, key: &str) -> Result<f32, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("Overlay {key} must be a finite native number"))
    }
}

fn native_vector(value: [f64; 3], key: &str) -> Result<DVec3, String> {
    let value = DVec3::from_array(value);
    if value.is_finite() && value.as_vec3().is_finite() {
        Ok(value)
    } else {
        Err(format!(
            "Overlay {key} must contain three finite native numbers"
        ))
    }
}

fn fade(value: f32, key: &str) -> Result<f32, String> {
    let value = native_number(value, key)?;
    let squared = if value > 0.0 { value * value } else { value };
    if !squared.is_finite() {
        return Err(format!(
            "Overlay {key} squared distance exceeds native float bounds"
        ));
    }
    Ok(squared)
}

fn material(raw: &str) -> Result<String, String> {
    if raw.contains('$') {
        return Err(if crate::light::parameter_name(raw).is_some() {
            format!("Overlay material {raw} requires a binding on the containing instance")
        } else {
            "An overlay material parameter requires $ followed by an ASCII identifier".into()
        });
    }
    let material =
        asset_relative(raw.trim()).map_err(|error| format!("Overlay material: {error}"))?;
    let material = material.strip_prefix("materials/").unwrap_or(&material);
    let material = material.strip_suffix(".vmt").unwrap_or(material);
    if material.is_empty() || material.contains(['"', '\n', '\r']) {
        return Err("Overlay material must name a relative game material".into());
    }
    Ok(material.to_owned())
}

fn number(entity: &Entity, key: &str, default: f32) -> Result<f32, String> {
    entity.properties.get(key).map_or(Ok(default), |raw| {
        raw.trim()
            .parse::<f32>()
            .map_err(|_| format!("Overlay {key} must be a finite native number"))
    })
}

fn side_budget(count: usize) -> Result<(), String> {
    if count > bsp::MAX_OVERLAY_FACES {
        return Err(format!(
            "Overlay sources exceed their {}-side allocation budget",
            bsp::MAX_OVERLAY_FACES
        ));
    }
    Ok(())
}

/// Where the build puts the entity of an overlay in the game.
pub fn position(entity: &Entity) -> Option<DVec3> {
    let origin = entity.properties.get("BasisOrigin")?;
    parse_vec3(origin)
}

fn vector(entity: &Entity, key: &str) -> Result<[f64; 3], String> {
    entity
        .properties
        .get(key)
        .and_then(parse_vec3)
        .map(|value| value.to_array())
        .ok_or_else(|| format!("Overlay {key} must contain three finite native numbers"))
}

pub fn is_overlay(entity: &Entity) -> bool {
    water::is_transition(entity)
        || entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("info_overlay"))
}

pub fn topmost_at<'a>(
    entities: impl Iterator<Item = &'a Entity>,
    side: u32,
    point: DVec3,
) -> Option<u32> {
    entities
        .filter(|entity| is_overlay(entity))
        .filter_map(|entity| {
            let definitions = if water::is_transition(entity) {
                water::parse(entity).ok()?
            } else {
                vec![parse(entity).ok()?]
            };
            definitions
                .iter()
                .filter(|definition| definition.covers(side, point))
                .map(|definition| (definition.options.render_order, entity.id))
                .max()
        })
        .max()
        .map(|(_, id)| id)
}

pub fn parse(entity: &Entity) -> Result<Definition, String> {
    if entity.solids.iter().any(|solid| !solid.hidden) {
        return Err("info_overlay is a point helper; remove its brush geometry".into());
    }
    let mut lists = entity.properties.get_all("sides");
    let list = lists.next().ok_or("Overlay requires a sides field")?;
    if lists.next().is_some() {
        return Err("Overlay sides property is ambiguous".into());
    }
    let mut sides = BTreeSet::new();
    for raw in list.split_whitespace() {
        let side = raw
            .parse::<u32>()
            .map_err(|_| "Overlay sides must contain integer VMF side IDs")?;
        sides.insert(side);
        side_budget(sides.len())?;
    }
    let mut points = [[0.0; 3]; 4];
    for (index, point) in points.iter_mut().enumerate() {
        *point = vector(entity, &format!("uv{index}"))?;
    }
    let mut definition = Definition {
        options: Options {
            material: entity.properties.get("material").unwrap_or("").into(),
            targetname: entity
                .properties
                .get("targetname")
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned),
            render_order: entity
                .properties
                .get("RenderOrder")
                .unwrap_or("0")
                .trim()
                .parse::<u16>()
                .map_err(|_| "Overlay RenderOrder must be an integer from 0 to 3")?,
            u: [number(entity, "StartU", 0.0)?, number(entity, "EndU", 1.0)?],
            v: [number(entity, "StartV", 0.0)?, number(entity, "EndV", 1.0)?],
            fade_min: number(entity, "fademindist", -1.0)?,
            fade_max: number(entity, "fademaxdist", 0.0)?,
        },
        sides: sides.into_iter().collect(),
        basis_origin: vector(entity, "BasisOrigin")?,
        basis_normal: vector(entity, "BasisNormal")?,
        basis_u: vector(entity, "BasisU")?,
        basis_v: vector(entity, "BasisV")?,
        uv_points: points,
    };
    definition.validate()?;
    definition.options.material = material(&definition.options.material)?;
    Ok(definition)
}

type PreparedTerrain = Result<surface::Prepared, String>;

pub struct Surfaces<'a> {
    root: &'a Vmf,
    terrain: LazyCell<PreparedTerrain, Box<dyn FnOnce() -> PreparedTerrain + 'a>>,
}

impl<'a> Surfaces<'a> {
    pub fn new(root: &'a Vmf, resolved: Option<&'a Vmf>) -> Self {
        Self::resolve_terrain(root, move || Ok(resolved.unwrap_or(root)))
    }

    pub fn resolve_terrain(
        root: &'a Vmf,
        resolve: impl FnOnce() -> Result<&'a Vmf, String> + 'a,
    ) -> Self {
        Self {
            root,
            terrain: LazyCell::new(Box::new(move || terrain::prepare(resolve()?))),
        }
    }
}

struct SourceFace<'a> {
    normal: DVec3,
    vertices: Vec<DVec3>,
    terrain: bool,
    planar: Option<terrain::Planar<'a>>,
}

impl SourceFace<'_> {
    fn frame(&self, base: bool) -> (DVec3, &[DVec3]) {
        if !base && let Some(planar) = &self.planar {
            return (planar.normal, &planar.corners);
        }
        (self.normal, &self.vertices)
    }
}

fn source_face<'a>(surfaces: &'a Surfaces<'_>, face: FaceId) -> Result<SourceFace<'a>, String> {
    let vmf = surfaces.root;
    let (solid, owner) = vmf
        .world
        .solids
        .iter()
        .map(|solid| (solid, None))
        .chain(
            vmf.entities
                .iter()
                .flat_map(|entity| entity.solids.iter().map(move |solid| (solid, Some(entity)))),
        )
        .find(|(solid, _)| solid.id == face.solid)
        .ok_or("Overlay target brush does not exist")?;
    if solid.hidden || owner.is_some_and(|entity| entity.hidden) {
        return Err("Overlay fitting requires a visible source face".into());
    }
    if owner.is_some_and(|entity| !crate::brush::is_detail(entity)) {
        return Err("Overlay fitting supports world and func_detail faces only".into());
    }
    let index = solid
        .sides
        .iter()
        .position(|side| side.id == face.side)
        .ok_or("Overlay face does not belong to the target brush")?;
    let geometry = BrushGeometry::from_solid(solid).map_err(|error| error.to_string())?;
    let target = geometry
        .faces
        .iter()
        .find(|target| target.side == index)
        .ok_or("Overlay target has no effective surface")?;
    if target
        .vertices
        .iter()
        .any(|point| !point.is_finite() || target.plane.distance_to(*point).abs() > ON_EPSILON)
    {
        return Err("Overlay fitting requires one convex planar quad face".into());
    }
    if target
        .vertices
        .iter()
        .any(|point| point.abs().max_element() > SOURCE_COORDINATE_LIMIT)
    {
        return Err(format!(
            "Overlay source vertices must fit ±{SOURCE_COORDINATE_LIMIT} units"
        ));
    }
    if let Some(info) = &solid.sides[index].displacement {
        let terrain::Target { base, planar } = terrain::target(surfaces, face, target, info)?;
        return Ok(SourceFace {
            normal: target.plane.normal,
            vertices: base.to_vec(),
            terrain: true,
            planar,
        });
    }
    if solid.sides.iter().any(|side| side.displacement.is_some()) {
        return Err("Overlay fitting does not support terrain brushes' cage faces".into());
    }
    Ok(SourceFace {
        normal: target.plane.normal,
        vertices: target.vertices.clone(),
        terrain: false,
        planar: None,
    })
}

pub fn is_terrain(vmf: &Vmf, face: FaceId) -> bool {
    vmf.solids()
        .find(|solid| solid.id == face.solid)
        .and_then(|solid| solid.sides.iter().find(|side| side.id == face.side))
        .is_some_and(|side| side.displacement.is_some())
}

fn sample_sources<'a>(
    surfaces: &'a Surfaces<'_>,
    faces: &[FaceId],
) -> Result<Vec<SourceFace<'a>>, String> {
    faces
        .iter()
        .map(|&face| {
            source_face(surfaces, face).map_err(|error| {
                if faces.len() == 1 {
                    error
                } else {
                    format!("Overlay brush {} face {}: {error}", face.solid, face.side)
                }
            })
        })
        .collect()
}

pub fn fit(surfaces: &Surfaces<'_>, face: FaceId, options: Options) -> Result<Definition, String> {
    fit_faces(surfaces, &[face], options)
}

fn fit_source(
    face: FaceId,
    normal: DVec3,
    vertices: &[DVec3],
    mut options: Options,
) -> Result<Definition, String> {
    let quad: [DVec3; 4] = vertices
        .try_into()
        .map_err(|_| "Overlay fitting requires one convex planar quad face")?;
    let [right, _] = placement::upright_axes(normal);
    let bottom_edge = |first: usize| {
        (quad[(first + 3) % 4] - quad[first])
            .normalize_or_zero()
            .dot(right)
    };
    let first = (1..4).fold(0, |best, next| {
        if bottom_edge(next) > bottom_edge(best) + BASIS_TOLERANCE {
            next
        } else {
            best
        }
    });
    let [bottom_left, top_left, top_right, bottom_right] =
        std::array::from_fn(|offset| quad[(first + offset) % 4]);
    let origin = quad.into_iter().sum::<DVec3>() * 0.25;
    let u = (bottom_right - bottom_left)
        .try_normalize()
        .ok_or("Overlay fitting requires nondegenerate quad edges")?;
    let v = normal.cross(u);
    let points = [top_left, bottom_left, bottom_right, top_right].map(|point| {
        let local = point - origin;
        [local.dot(u), local.dot(v), 0.0]
    });
    options.material = material(&options.material)?;
    options.targetname = options.targetname.filter(|name| !name.trim().is_empty());
    let definition = Definition {
        options,
        sides: vec![face.side],
        basis_origin: origin.to_array(),
        basis_normal: normal.to_array(),
        basis_u: u.to_array(),
        basis_v: v.to_array(),
        uv_points: points,
    };
    definition.validate()?;
    Ok(definition)
}

pub fn fit_faces(
    surfaces: &Surfaces<'_>,
    faces: &[FaceId],
    options: Options,
) -> Result<Definition, String> {
    side_budget(faces.len())?;
    if faces.is_empty() {
        return Err("Overlay fitting requires at least one source face".into());
    }
    surfaces
        .root
        .validate_ids()
        .map_err(|error| error.to_string())?;
    if faces.iter().copied().collect::<BTreeSet<_>>().len() != faces.len() {
        return Err("Overlay fitting requires distinct source faces".into());
    }
    let sources = sample_sources(surfaces, faces)?;
    let (mut definition, bounds) = source_frame(faces, &sources, 0, options)?;
    if let Some((mins, maxs)) = bounds {
        definition.sides = faces.iter().map(|face| face.side).collect();
        definition.sides.sort_unstable();
        definition.uv_points = [
            [mins[0], maxs[1], 0.0],
            [mins[0], mins[1], 0.0],
            [maxs[0], mins[1], 0.0],
            [maxs[0], maxs[1], 0.0],
        ];
        definition.validate()?;
        validate_editable_projection(&definition, &definition)?;
    }
    Ok(definition)
}

type LocalBounds = ([f64; 2], [f64; 2]);

fn source_frame(
    faces: &[FaceId],
    sources: &[SourceFace<'_>],
    reference: usize,
    options: Options,
) -> Result<(Definition, Option<LocalBounds>), String> {
    if !sources.iter().any(|source| source.terrain) {
        return checked_frame(faces, sources, reference, options, false);
    }
    if sources
        .iter()
        .all(|source| !source.terrain || source.planar.is_some())
        && let Ok(frame) = checked_frame(faces, sources, reference, options.clone(), false)
    {
        return Ok(frame);
    }
    checked_frame(faces, sources, reference, options, true)
}

fn checked_frame(
    faces: &[FaceId],
    sources: &[SourceFace<'_>],
    reference: usize,
    options: Options,
    base: bool,
) -> Result<(Definition, Option<LocalBounds>), String> {
    let anchor = &sources[reference];
    let (normal, vertices) = anchor.frame(base);
    let definition = fit_source(faces[reference], normal, vertices, options)?;
    let bounds = if faces.len() == 1 {
        if anchor.terrain {
            validate_editable_projection(&definition, &definition)?;
        }
        None
    } else {
        Some(projection_bounds(faces, sources, &definition, base)?)
    };
    Ok((definition, bounds))
}

fn projection_bounds(
    faces: &[FaceId],
    sources: &[SourceFace<'_>],
    definition: &Definition,
    base: bool,
) -> Result<LocalBounds, String> {
    let origin = DVec3::from_array(definition.basis_origin);
    let normal = DVec3::from_array(definition.basis_normal);
    let u = DVec3::from_array(definition.basis_u);
    let v = DVec3::from_array(definition.basis_v);
    let mut mins = [f64::INFINITY; 2];
    let mut maxs = [f64::NEG_INFINITY; 2];
    for (index, (face, source)) in faces.iter().zip(sources).enumerate() {
        let (source_normal, vertices) = source.frame(base);
        let planar_samples = source
            .planar
            .iter()
            .filter(|_| !base)
            .flat_map(terrain::Planar::samples);
        if normal.dot(source_normal) < 1.0 - COPLANAR_NORMAL_TOLERANCE
            || vertices
                .iter()
                .chain(planar_samples)
                .any(|point| normal.dot(*point - origin).abs() > ON_EPSILON)
        {
            let support = if base { " support base" } else { "" };
            return Err(format!(
                "Overlay brush {} face {}{support} must be coplanar with the reference and face the same direction",
                face.solid, face.side
            ));
        }
        if source.terrain && normal.dot(source.normal) <= BASIS_TOLERANCE {
            return Err(format!(
                "Overlay brush {} face {} is edge-on to its native projection",
                face.solid, face.side
            ));
        }
        for other in &sources[..index] {
            if (source.terrain || other.terrain)
                && terrain::overlapping_interiors(vertices, other.frame(base).1, normal)
            {
                return Err(format!(
                    "Overlay brush {} face {} overlaps another bound support",
                    face.solid, face.side
                ));
            }
        }
        for &point in vertices {
            let local = point - origin;
            for (axis, coordinate) in [local.dot(u), local.dot(v)].into_iter().enumerate() {
                mins[axis] = mins[axis].min(coordinate);
                maxs[axis] = maxs[axis].max(coordinate);
            }
        }
    }
    Ok((mins, maxs))
}

fn existing_definition(vmf: &Vmf, id: u32) -> Result<Definition, String> {
    vmf.validate_ids().map_err(|error| error.to_string())?;
    let entity = vmf
        .entities
        .iter()
        .find(|entity| entity.id == id)
        .ok_or("Overlay entity does not exist")?;
    parse_editable(entity)
}

pub fn parse_editable(entity: &Entity) -> Result<Definition, String> {
    if !entity.hidden && water::is_transition(entity) {
        if entity.properties.get_all("origin").count() > 1 {
            return Err("Water overlay editing requires at most one helper origin".into());
        }
        return water::editable(entity);
    }
    if entity.hidden
        || !entity
            .classname()
            .is_some_and(|class| class.eq_ignore_ascii_case("info_overlay"))
    {
        return Err("Select one visible info_overlay or info_overlay_transition entity".into());
    }
    for key in [
        "origin",
        "sides",
        "BasisOrigin",
        "BasisNormal",
        "BasisU",
        "BasisV",
        "uv0",
        "uv1",
        "uv2",
        "uv3",
    ] {
        if entity.properties.get_all(key).count() > 1 {
            return Err(format!("Overlay refit requires one {key} field"));
        }
    }
    parse(entity)
}

pub fn refit_sources(vmf: &Vmf, id: u32) -> Result<(Vec<FaceId>, Definition), String> {
    let existing = existing_definition(vmf, id)?;
    let faces = resolve_sources(vmf, &existing)?;
    Ok((faces, existing))
}

fn resolve_sources(vmf: &Vmf, existing: &Definition) -> Result<Vec<FaceId>, String> {
    existing
        .sides
        .iter()
        .map(|side| {
            let solid = vmf
                .solids()
                .find(|solid| solid.sides.iter().any(|candidate| candidate.id == *side))
                .ok_or_else(|| format!("Overlay bound source side {side} does not exist"))?;
            Ok(FaceId {
                solid: solid.id,
                side: *side,
            })
        })
        .collect()
}

pub struct BoundSources {
    pub faces: Vec<FaceId>,
    pub references: Vec<FaceId>,
    definition: Definition,
    plane: Definition,
}

pub fn checked_bound_sources(surfaces: &Surfaces<'_>, id: u32) -> Result<BoundSources, String> {
    checked_bound_definition(surfaces, existing_definition(surfaces.root, id)?)
}

fn checked_bound_definition(
    surfaces: &Surfaces<'_>,
    definition: Definition,
) -> Result<BoundSources, String> {
    let faces = resolve_sources(surfaces.root, &definition)?;
    let sources = sample_sources(surfaces, &faces)?;
    let mut references = Vec::new();
    let mut reference = None;
    for (index, (&face, source)) in faces.iter().zip(&sources).enumerate() {
        if source_frame(
            &[face],
            std::slice::from_ref(source),
            0,
            definition.options.clone(),
        )
        .is_ok()
        {
            references.push(face);
            reference.get_or_insert(index);
        }
    }
    let reference = reference.ok_or("Overlay editing requires an eligible bound quad")?;
    let (plane, _) = source_frame(&faces, &sources, reference, definition.options.clone())?;
    Ok(BoundSources {
        faces,
        references,
        definition,
        plane,
    })
}

pub fn fit_existing(surfaces: &Surfaces<'_>, id: u32) -> Result<(FaceId, Definition), String> {
    let existing = existing_definition(surfaces.root, id)?;
    let [side] = existing.sides.as_slice() else {
        return Err("Overlay refit requires exactly one existing bound source side".into());
    };
    let solid = surfaces
        .root
        .solids()
        .find(|solid| solid.sides.iter().any(|candidate| candidate.id == *side))
        .ok_or("Overlay bound source side does not exist")?;
    let face = FaceId {
        solid: solid.id,
        side: *side,
    };
    let definition = fit(surfaces, face, existing.upright().options)?;
    Ok((face, definition))
}

pub fn fit_existing_refit(
    surfaces: &Surfaces<'_>,
    id: u32,
    reference: Option<FaceId>,
) -> Result<(Vec<FaceId>, Definition), String> {
    let existing = existing_definition(surfaces.root, id)?;
    if existing.sides.len() == 1 {
        let (face, definition) = fit_existing(surfaces, id)?;
        if reference.is_some_and(|reference| reference != face) {
            return Err("Overlay reference must belong to the existing source bindings".into());
        }
        check_room(
            surfaces.root,
            id,
            &definition,
            Change::Projection { sides: true },
        )?;
        return Ok((vec![face], definition));
    }
    let (mut faces, existing) = refit_sources(surfaces.root, id)?;
    let reference =
        reference.ok_or("Choose a reference face from the overlay's existing bindings")?;
    let index = faces
        .iter()
        .position(|face| *face == reference)
        .ok_or("Overlay reference must belong to the existing source bindings")?;
    faces.remove(index);
    faces.insert(0, reference);
    let definition = fit_faces(surfaces, &faces, existing.upright().options)?;
    check_room(
        surfaces.root,
        id,
        &definition,
        Change::Projection { sides: false },
    )?;
    Ok((faces, definition))
}

pub fn editable_corners(surfaces: &Surfaces<'_>, id: u32) -> Result<(FaceId, Definition), String> {
    let (faces, definition) = editable_corner_faces(surfaces, id)?;
    Ok((faces[0], definition))
}

fn single_corner_sources(surfaces: &Surfaces<'_>, id: u32) -> Result<BoundSources, String> {
    let (face, fitted) = fit_existing(surfaces, id)?;
    let existing = existing_definition(surfaces.root, id)?;
    validate_editable_projection(&existing, &fitted)?;
    Ok(BoundSources {
        faces: vec![face],
        references: vec![face],
        definition: existing,
        plane: fitted,
    })
}

fn corner_sources(surfaces: &Surfaces<'_>, id: u32) -> Result<BoundSources, String> {
    let definition = existing_definition(surfaces.root, id)?;
    if definition.sides.len() == 1 {
        return single_corner_sources(surfaces, id);
    }
    let sources = checked_bound_definition(surfaces, definition)?;
    validate_editable_projection(&sources.definition, &sources.plane)?;
    Ok(sources)
}

pub fn editable_corner_faces(
    surfaces: &Surfaces<'_>,
    id: u32,
) -> Result<(Vec<FaceId>, Definition), String> {
    let sources = corner_sources(surfaces, id)?;
    Ok((sources.faces, sources.definition))
}

fn validate_editable_projection(
    definition: &Definition,
    source: &Definition,
) -> Result<(), String> {
    let normal = DVec3::from_array(source.basis_normal);
    let origin = DVec3::from_array(source.basis_origin);
    let native_origin = DVec3::from_array(definition.basis_origin).as_vec3();
    let native_normal = DVec3::from_array(definition.basis_normal).as_vec3();
    let native_u = DVec3::from_array(definition.basis_u).as_vec3();
    let handedness = if DVec3::from_array(definition.basis_normal)
        .cross(DVec3::from_array(definition.basis_u))
        .dot(DVec3::from_array(definition.basis_v))
        < 0.0
    {
        -1.0
    } else {
        1.0
    };
    let native_v = native_normal.cross(native_u) * handedness;
    let native_points = definition
        .uv_points
        .map(|point| native_origin + native_u * point[0] as f32 + native_v * point[1] as f32);
    if normal.dot(DVec3::from_array(definition.basis_normal)).abs() < 1.0 - BASIS_TOLERANCE
        || definition
            .corners()
            .iter()
            .any(|point| normal.dot(DVec3::from_array(*point) - origin).abs() > ON_EPSILON)
        || native_points.iter().any(|point| {
            normal.dot(point.as_dvec3() - origin).abs() > ON_EPSILON
                || point.abs().max_element() > SOURCE_COORDINATE_LIMIT as f32
        })
    {
        return Err("Overlay corners must lie on the existing source projection plane at native precision; use Refit to its faces after moving its source".into());
    }
    if native_points
        .iter()
        .zip(definition.corners())
        .any(|(native, authored)| {
            !native
                .as_dvec3()
                .abs_diff_eq(DVec3::from_array(authored), ON_EPSILON)
        })
    {
        return Err("Overlay corner frame differs from native projection precision; use Refit to its faces before editing corners".into());
    }
    let mut turn = 0.0f64;
    for index in 0..4 {
        let [a, b, c] = [index, (index + 1) % 4, (index + 2) % 4].map(|index| native_points[index]);
        let cross = (b - a).cross(c - b).as_dvec3().dot(normal);
        if cross.abs() < QUAD_AREA_EPSILON || (turn != 0.0 && cross.signum() != turn.signum()) {
            return Err(
                "Overlay corners collapse or lose convexity at native world-coordinate precision"
                    .into(),
            );
        }
        turn = cross;
    }
    Ok(())
}

pub fn with_corners(
    surfaces: &Surfaces<'_>,
    id: u32,
    corners: [[f64; 2]; 4],
) -> Result<(FaceId, Definition), String> {
    let (faces, definition) = with_corner_faces(surfaces, id, corners)?;
    Ok((faces[0], definition))
}

pub fn with_corner_faces(
    surfaces: &Surfaces<'_>,
    id: u32,
    corners: [[f64; 2]; 4],
) -> Result<(Vec<FaceId>, Definition), String> {
    let sources = corner_sources(surfaces, id)?;
    let mut definition = sources.definition;
    for (point, corner) in definition.uv_points.iter_mut().zip(corners) {
        point[0] = corner[0];
        point[1] = corner[1];
    }
    definition.validate()?;
    validate_editable_projection(&definition, &sources.plane)?;
    check_room(surfaces.root, id, &definition, Change::Corners)?;
    Ok((sources.faces, definition))
}

pub fn edit_corners(
    tx: &mut Transaction<'_>,
    resolved: Option<&Vmf>,
    id: u32,
    corners: [[f64; 2]; 4],
) -> Result<ObjectId, EditError> {
    let (_, definition) = with_corners(&Surfaces::new(tx.document().vmf(), resolved), id, corners)
        .map_err(EditError::Invalid)?;
    let stored_v = definition.options.v;
    store(tx.entity_mut(id)?, &definition, stored_v, Change::Corners)
        .map_err(EditError::Invalid)?;
    Ok(ObjectId::Entity(id))
}

/// What an edit writes into an overlay.
#[derive(Clone, Copy)]
enum Change {
    Corners,
    Projection { sides: bool },
}

/// A water overlay can only store a limited number of settings.
fn check_room(vmf: &Vmf, id: u32, definition: &Definition, change: Change) -> Result<(), String> {
    let mut entities = vmf.entities.iter();
    let water = entities.find(|entity| entity.id == id && water::is_transition(entity));
    let Some(water) = water else {
        return Ok(());
    };
    let stored_v = parse_editable(water)?.options.v;
    store(&mut water.clone(), definition, stored_v, change)
}

pub fn fit_rebind(surfaces: &Surfaces<'_>, id: u32, source: FaceId) -> Result<Definition, String> {
    let (previous, existing) = fit_existing(surfaces, id)?;
    if previous == source {
        return Err("Choose a different destination face, or use Refit to its faces".into());
    }
    fit(surfaces, source, existing.options)
}

pub fn rebind_sources(
    surfaces: &Surfaces<'_>,
    id: u32,
) -> Result<(Vec<FaceId>, Definition), String> {
    let existing = existing_definition(surfaces.root, id)?;
    if existing.sides.len() == 1 {
        let (face, definition) = fit_existing(surfaces, id)?;
        return Ok((vec![face], definition));
    }
    let bound = checked_bound_definition(surfaces, existing)?;
    Ok((bound.faces, bound.definition))
}

pub fn fit_rebind_faces(
    surfaces: &Surfaces<'_>,
    id: u32,
    sources: &[FaceId],
) -> Result<(Vec<FaceId>, Definition), String> {
    side_budget(sources.len())?;
    let (previous, existing) = rebind_sources(surfaces, id)?;
    let change = Change::Projection { sides: true };
    if previous.len() == 1 && sources.len() == 1 {
        let definition = fit_rebind(surfaces, id, sources[0])?;
        check_room(surfaces.root, id, &definition, change)?;
        return Ok((previous, definition));
    }
    let definition = fit_faces(surfaces, sources, existing.upright().options)?;
    if previous.iter().copied().collect::<BTreeSet<_>>()
        == sources.iter().copied().collect::<BTreeSet<_>>()
    {
        return Err("Choose different destination faces, or use Refit to its faces".into());
    }
    check_room(surfaces.root, id, &definition, change)?;
    Ok((previous, definition))
}

pub fn refit_with_reference(
    tx: &mut Transaction<'_>,
    resolved: Option<&Vmf>,
    id: u32,
    reference: Option<FaceId>,
) -> Result<ObjectId, EditError> {
    let (faces, definition) =
        fit_existing_refit(&Surfaces::new(tx.document().vmf(), resolved), id, reference)
            .map_err(EditError::Invalid)?;
    write_projection(tx, id, &definition, faces.len() == 1)
}

pub fn rebind_faces(
    tx: &mut Transaction<'_>,
    resolved: Option<&Vmf>,
    id: u32,
    sources: &[FaceId],
) -> Result<ObjectId, EditError> {
    let (_, definition) =
        fit_rebind_faces(&Surfaces::new(tx.document().vmf(), resolved), id, sources)
            .map_err(EditError::Invalid)?;
    write_projection(tx, id, &definition, true)
}

fn write_projection(
    tx: &mut Transaction<'_>,
    id: u32,
    definition: &Definition,
    update_bindings: bool,
) -> Result<ObjectId, EditError> {
    let stored_v = existing_definition(tx.document().vmf(), id)
        .map_err(EditError::Invalid)?
        .options
        .v;
    let change = Change::Projection {
        sides: update_bindings,
    };
    store(tx.entity_mut(id)?, definition, stored_v, change).map_err(EditError::Invalid)?;
    Ok(ObjectId::Entity(id))
}

fn store(
    entity: &mut Entity,
    definition: &Definition,
    stored_v: [f32; 2],
    change: Change,
) -> Result<(), String> {
    let definition = &definition.clone().front_facing();
    let mut fields = Vec::new();
    if let Change::Projection { sides } = change {
        let basis = [
            ("BasisOrigin", definition.basis_origin),
            ("BasisNormal", definition.basis_normal),
            ("BasisU", definition.basis_u),
            ("BasisV", definition.basis_v),
        ];
        let vector = |value| format_vec3(DVec3::from_array(value));
        fields.extend(basis.map(|(key, value)| (key.to_owned(), vector(value))));
        if sides {
            let sides = definition.sides.iter().map(u32::to_string);
            fields.push(("sides".into(), sides.collect::<Vec<_>>().join(" ")));
        }
        entity
            .properties
            .set("origin", vector(definition.basis_origin));
    }
    fields.extend(changed_corner_fields(definition, stored_v));
    if water::is_transition(entity) {
        return water::update(entity, fields);
    }
    for (key, value) in fields {
        entity.properties.set(key, value);
    }
    Ok(())
}

fn corner_fields(definition: &Definition) -> impl Iterator<Item = (String, String)> + '_ {
    definition
        .uv_points
        .iter()
        .enumerate()
        .map(|(index, point)| (format!("uv{index}"), format_vec3(DVec3::from_array(*point))))
}

fn changed_corner_fields(definition: &Definition, stored_v: [f32; 2]) -> Vec<(String, String)> {
    if definition.options.v == stored_v {
        corner_fields(definition).collect()
    } else {
        texture_corner_fields(definition)
    }
}

fn texture_corner_fields(definition: &Definition) -> Vec<(String, String)> {
    let [start, end] = definition
        .options
        .v
        .map(|value| format_number(f64::from(value)));
    corner_fields(definition)
        .chain([("StartV".into(), start), ("EndV".into(), end)])
        .collect()
}

pub fn create_faces(
    tx: &mut Transaction<'_>,
    resolved: Option<&Vmf>,
    faces: &[FaceId],
    options: Options,
    water_transition: bool,
) -> Result<ObjectId, EditError> {
    if water_transition {
        water::validate_options(&options).map_err(EditError::Invalid)?;
    }
    let definition = fit_faces(
        &Surfaces::new(tx.document().vmf(), resolved),
        faces,
        options,
    )
    .map_err(EditError::Invalid)?;
    create_definition(tx, &definition, water_transition)
}

fn create_definition(
    tx: &mut Transaction<'_>,
    definition: &Definition,
    water_transition: bool,
) -> Result<ObjectId, EditError> {
    let definition = &definition.clone().front_facing();
    let options = &definition.options;
    let mut properties = vec![
        ("material".into(), options.material.clone()),
        (
            "sides".into(),
            definition
                .sides
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        (
            "BasisOrigin".into(),
            format_vec3(DVec3::from_array(definition.basis_origin)),
        ),
        (
            "BasisNormal".into(),
            format_vec3(DVec3::from_array(definition.basis_normal)),
        ),
        (
            "BasisU".into(),
            format_vec3(DVec3::from_array(definition.basis_u)),
        ),
        (
            "BasisV".into(),
            format_vec3(DVec3::from_array(definition.basis_v)),
        ),
        ("RenderOrder".into(), options.render_order.to_string()),
    ];
    properties.extend(corner_fields(definition));
    for (key, value) in [
        ("StartU", options.u[0]),
        ("EndU", options.u[1]),
        ("StartV", options.v[0]),
        ("EndV", options.v[1]),
        ("fademindist", options.fade_min),
        ("fademaxdist", options.fade_max),
    ] {
        properties.push((key.into(), format_number(f64::from(value))));
    }
    if let Some(name) = &options.targetname {
        properties.push(("targetname".into(), name.clone()));
    }
    let origin = Some(DVec3::from_array(definition.basis_origin));
    if water_transition {
        let id = edit::create_entity(tx, water::CLASSNAME, origin, &[], Vec::new())?;
        let ObjectId::Entity(entity) = id else {
            unreachable!()
        };
        let entity = tx.entity_mut(entity)?;
        entity.extra.push(water::encode(properties));
        water::editable(entity).map_err(EditError::Invalid)?;
        return Ok(id);
    }
    edit::create_entity(tx, "info_overlay", origin, &properties, Vec::new())
}
