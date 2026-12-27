//! The VMF converted into compiler brushes, sides and entities.

use std::collections::{BTreeMap, HashMap};

use glam::DVec3;
use map_core::Plane;
use map_core::brush::BrushGeometry;
use source_formats::bsp::{self, contents};
use source_formats::gamefs::GameFs;
use source_formats::vmf::{Entity, Side, Solid, Vmf};

use crate::materials::{BrushContents, Materials, PropSourceMode, Requirements};
use crate::planes::PlaneSet;
use crate::winding::Winding;
use crate::{Control, Diagnostic, Report};

mod fog_environment;
mod rope_collision;
pub use fog_environment::{
    FogEnvironmentGeometry, FogEnvironmentNode, FogLiquidVolume, MAX_FOG_ENVIRONMENT_LIQUIDS,
    MAX_FOG_ENVIRONMENT_NODES,
};

#[path = "bevels.rs"]
mod bevels;

#[path = "support.rs"]
mod support;

#[path = "origins.rs"]
pub(crate) mod origins;
pub use origins::{NodrawBrushModel, nodraw_brush_model, nodraw_brush_model_origin};

mod spawn_collision;
pub use spawn_collision::{
    BrushCollisionPose, BrushCollisionScene, RuntimePropPose, initial_prop_collision_pose,
};
pub(crate) use spawn_collision::{collision_number, slide_projection};

#[path = "cubemaps.rs"]
mod cubemaps;

#[path = "occluders.rs"]
pub(crate) mod occluders;

#[path = "terrain.rs"]
pub(crate) mod terrain;
pub use terrain::Terrain;

const MAX_UNSUPPORTED_MATERIAL_EXAMPLES: usize = 4;
pub use map_core::checks::SOURCE_COORDINATE_LIMIT as MAX_COMPILE_COORD;

pub(crate) fn within_compile_bounds(point: DVec3) -> bool {
    point.is_finite() && point.abs().max_element() <= MAX_COMPILE_COORD
}

fn bounds_error(object: String) -> Diagnostic {
    Diagnostic::error(
        format!(
            "Source compilation requires finite geometry and origins within ±{MAX_COMPILE_COORD} units; move this object inside the compile bounds"
        ),
        Some(object),
        None,
    )
}

pub fn unresolved_instance_class(classname: &str) -> bool {
    ["func_instance", "func_instance_parms"]
        .iter()
        .any(|name| name.eq_ignore_ascii_case(classname))
}

pub fn unresolved_instance_diagnostic(entity: &Entity) -> Option<Diagnostic> {
    let classname = entity.classname()?;
    (!entity.hidden && unresolved_instance_class(classname)).then(|| {
        Diagnostic::error(
            format!(
                "{classname} requires referenced-map instance expansion, which is not implemented; resolve it into ordinary map content or hide/remove the helper before building"
            ),
            Some(format!("entity:{}", entity.id)),
            entity.origin().filter(|point| within_compile_bounds(*point)),
        )
    })
}

pub fn unsupported_entity_class(classname: &str) -> bool {
    unresolved_instance_class(classname)
}

#[derive(Debug, Clone)]
pub struct MapSide {
    pub source_id: Option<u32>,
    /// Outward-facing plane.
    pub plane: usize,
    pub material: usize,
    pub texinfo: usize,
    pub smoothing_groups: u32,
    /// The side's polygon; `None` for bevels.
    pub winding: Option<Winding>,
    pub bevel: bool,
    /// Whether this side becomes a visible face.
    pub visible: bool,
}

#[derive(Debug, Clone)]
pub struct MapBrush {
    /// VMF solid id.
    pub id: u32,
    pub entity: usize,
    pub contents: i32,
    pub sides: Vec<MapSide>,
    pub submerged_top: Option<MapSide>,
    pub mins: DVec3,
    pub maxs: DVec3,
}

impl MapBrush {
    pub(crate) fn material_sides(&self) -> impl Iterator<Item = &MapSide> {
        self.sides
            .iter()
            .chain(&self.submerged_top)
            .filter(|side| !side.bevel)
    }

    /// Brushes whose planes split the world tree.
    pub fn structural(&self) -> bool {
        self.contents & contents::DETAIL == 0
            && self.contents
                & (contents::SOLID
                    | contents::WINDOW
                    | contents::GRATE
                    | contents::WATER
                    | contents::SLIME
                    | contents::AREAPORTAL)
                != 0
    }

    pub(crate) fn liquid_pool(&self) -> bool {
        self.entity == 0 && self.structural() && self.contents & crate::water::LIQUID_CONTENTS != 0
    }

    pub(crate) fn liquid_detail(&self) -> bool {
        self.entity == 0
            && self.contents & contents::DETAIL != 0
            && self.contents & crate::water::LIQUID_CONTENTS != 0
    }

    pub fn points(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.sides
            .iter()
            .filter_map(|s| s.winding.as_ref())
            .flat_map(|w| w.0.iter().copied())
    }
}

#[derive(Debug, Clone)]
pub struct MapEntity {
    pub id: u32,
    pub classname: String,
    /// Key/values and outputs, in VMF order.
    pub properties: Vec<(String, String)>,
    pub brushes: Vec<usize>,
    pub origin: Option<DVec3>,
}

#[derive(Debug, Default)]
pub struct TexInfos {
    pub infos: Vec<bsp::TexInfo>,
    by_bits: HashMap<[u32; 18], usize>,
}

impl TexInfos {
    pub fn add(&mut self, info: bsp::TexInfo) -> usize {
        let bits: [u32; 18] = bytemuck_bits(&info);
        *self.by_bits.entry(bits).or_insert_with(|| {
            self.infos.push(info);
            self.infos.len() - 1
        })
    }
}

fn bytemuck_bits(info: &bsp::TexInfo) -> [u32; 18] {
    let mut bits = [0u32; 18];
    let floats = info
        .texture_vecs
        .iter()
        .chain(&info.lightmap_vecs)
        .flatten();
    for (slot, value) in bits.iter_mut().zip(floats) {
        *slot = value.to_bits();
    }
    bits[16] = info.flags as u32;
    bits[17] = info.texdata as u32;
    bits
}

/// Native texture rows followed by lightmap rows, using the map loader's brush-model origin.
pub fn native_side_projections(side: &Side, origin: DVec3) -> Result<[[[f32; 4]; 2]; 2], String> {
    let normal = Plane::from_points(side.plane.0)
        .ok_or_else(|| format!("side:{}: texture projection needs a valid plane", side.id))?
        .normal;
    map_core::surface::validate_projection(side, normal, &side.plane.0)
        .and_then(|()| map_core::surface::validate_lightmap_scale(side.lightmap_scale))
        .map_err(|error| format!("side:{}: {error}", side.id))?;
    let lightmap_scale = f64::from(side.lightmap_scale);
    let vec = |axis: &source_formats::vmf::UvAxis| {
        let a = axis.axis / axis.scale;
        [
            a.x as f32,
            a.y as f32,
            a.z as f32,
            (axis.offset + origin.dot(a)) as f32,
        ]
    };
    let lightmap_vec = |axis: &source_formats::vmf::UvAxis| {
        let a = axis.axis / lightmap_scale;
        [
            a.x as f32,
            a.y as f32,
            a.z as f32,
            (axis.offset * axis.scale / lightmap_scale + origin.dot(a)) as f32,
        ]
    };
    let projections = [
        [vec(&side.u_axis), vec(&side.v_axis)],
        [lightmap_vec(&side.u_axis), lightmap_vec(&side.v_axis)],
    ];
    if projections
        .iter()
        .flatten()
        .flatten()
        .any(|value| !value.is_finite())
    {
        return Err(format!(
            "side:{}: texture/lightmap projections must fit finite native floats",
            side.id
        ));
    }
    Ok(projections)
}

#[derive(Default)]
pub(crate) struct LoadOptions<'a> {
    pub prop_sources: Option<PropSourceMode>,
    pub material_sources: Option<&'a crate::asset_sources::BuildMaterialSources>,
    pub brush_texture_shadows: bool,
    pub liquid_cuts: Option<&'a crate::cordons::liquid::Cuts<'a>>,
}

pub struct Map<'a> {
    pub planes: PlaneSet,
    pub materials: Materials<'a>,
    pub texinfos: TexInfos,
    /// Material index of each texdata entry.
    pub texdata: Vec<usize>,
    pub(crate) water_bottom_texinfos: HashMap<usize, usize>,
    pub(crate) split_liquid_sides: BTreeMap<u32, (u32, DVec3)>,
    pub(crate) liquid: crate::physics::liquid::Controls,
    pub(crate) water_analogs: BTreeMap<usize, crate::water_analog::Carrier>,
    pub brushes: Vec<MapBrush>,
    /// Entity 0 is worldspawn.
    pub entities: Vec<MapEntity>,
    pub cubemaps: Vec<bsp::Cubemap>,
    pub(crate) occluders: Vec<occluders::Definition>,
    pub terrains: Vec<Terrain>,
    terrain_materials: Option<terrain::MaterialPolicy>,
    pub(crate) area_portals: Vec<crate::areas::PortalBrush>,
    pub(crate) overlays: crate::overlays::Plan,
    pub(crate) hints: Vec<crate::hints::Hint>,
    pub(crate) visclusters: Vec<crate::visclusters::Definition>,
    pub(crate) viscluster_attempts: usize,
    pub(crate) viscluster_work: usize,
    brush_side_count: usize,
    unsupported_materials: HashMap<usize, UnsupportedMaterialDiagnostic>,
}

struct UnsupportedMaterialDiagnostic {
    diagnostic: usize,
    brushes: usize,
    sides: usize,
    last_brush: u32,
    examples: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootSide {
    pub owner: map_core::ObjectId,
    pub solid: u32,
    pub side: u32,
}

#[derive(Debug)]
pub struct UnsupportedBrush {
    pub owner: map_core::ObjectId,
    pub solid: u32,
    pub bounds: Option<(DVec3, DVec3)>,
}

#[derive(Debug)]
pub struct PreparedTerrain {
    pub source: RootSide,
    pub bounds: (DVec3, DVec3),
    pub mesh: map_core::displacement::DisplacementMesh,
    pub smoothing_angle: Option<f64>,
    pub neighborhood: std::sync::Arc<map_core::displacement::surface::NeighborGraph>,
}

/// Flat world/detail conversion, not a complete region or unsupported-content inventory.
/// A resolver must classify omitted geometry from the original VMF before admitting this topology.
pub struct PreparedWorld<'a> {
    pub map: Map<'a>,
    pub source_sides: std::collections::BTreeMap<u32, RootSide>,
    pub displacements: Vec<UnsupportedBrush>,
    pub terrain_surfaces: Vec<PreparedTerrain>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GeometryScope {
    World,
    Collision,
    TerrainCollision,
}

pub fn validate_pool_brush(vmf: &Vmf, solid: &Solid, fs: &GameFs) -> Result<(), String> {
    if solid.hidden || solid.sides.iter().any(|side| side.displacement.is_some()) {
        return Err(crate::physics::liquid::ineligible(solid.id));
    }
    let mut map = Map::empty(fs, Requirements::GeometrySemantics);
    map.add_world(vmf);
    let mut report = Report::default();
    map.add_brush(solid, 0, 0, None, &mut report, &Control::default())?;
    if report.has_errors() {
        return Err(report.preparation_error(
            "Pool settings",
            crate::physics::liquid::ineligible(solid.id),
        ));
    }
    if !map
        .brushes
        .first()
        .is_some_and(|brush| crate::water::horizontal_surface(&map, brush).is_some())
    {
        return Err(crate::physics::liquid::ineligible(solid.id));
    }
    Ok(())
}

impl<'a> Map<'a> {
    fn empty(fs: &'a GameFs, requirements: Requirements) -> Self {
        Self {
            planes: PlaneSet::default(),
            materials: Materials::with_requirements(fs, requirements),
            texinfos: TexInfos::default(),
            texdata: Vec::new(),
            water_bottom_texinfos: HashMap::new(),
            split_liquid_sides: BTreeMap::new(),
            liquid: Default::default(),
            water_analogs: BTreeMap::new(),
            brushes: Vec::new(),
            entities: Vec::new(),
            cubemaps: Vec::new(),
            occluders: Vec::new(),
            terrains: Vec::new(),
            terrain_materials: None,
            area_portals: Vec::new(),
            overlays: crate::overlays::Plan::default(),
            hints: Vec::new(),
            visclusters: Vec::new(),
            viscluster_attempts: 0,
            viscluster_work: 0,
            brush_side_count: 0,
            unsupported_materials: HashMap::new(),
        }
    }

    fn add_world(&mut self, vmf: &Vmf) {
        let mut properties: Vec<(String, String)> = vmf
            .world
            .properties
            .iter()
            .filter(|(key, _)| {
                !map_core::editor_metadata::is_storage_key(key)
                    && !key.eq_ignore_ascii_case(crate::MATERIAL_EMISSION_FILE_KEY)
                    && !key.eq_ignore_ascii_case(crate::MATERIAL_EMISSION_NATIVE_DIRECT_KEY)
                    && !key.eq_ignore_ascii_case(crate::MATERIAL_EMISSION_EXACT_VISIBILITY_KEY)
                    && !key.eq_ignore_ascii_case(crate::GENERATED_DETAIL_LIGHTING_TINT_KEY)
                    && map_core::liquid::LiquidField::from_key(key).is_none()
            })
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        if !properties.iter().any(|(key, _)| key == "classname") {
            properties.insert(0, ("classname".into(), "worldspawn".into()));
        }
        self.entities.push(MapEntity {
            id: vmf.world.id,
            classname: "worldspawn".into(),
            properties,
            brushes: Vec::new(),
            origin: None,
        });
    }

    /// Converts flat world/func_detail brushes; other entity geometry requires separate admission.
    pub fn prepare_world_geometry_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        report: &mut Report,
        control: &Control,
    ) -> Result<PreparedWorld<'a>, String> {
        Self::prepare_geometry_controlled(vmf, fs, report, control, GeometryScope::World, None)
    }

    pub fn prepare_sky_geometry_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        sources: &crate::asset_sources::BuildMaterialSources,
        report: &mut Report,
        control: &Control,
    ) -> Result<PreparedWorld<'a>, String> {
        Self::prepare_geometry_controlled(
            vmf,
            fs,
            report,
            control,
            GeometryScope::World,
            Some(sources),
        )
    }

    /// Converts static world/detail collision, including native terrain.
    pub fn prepare_collision_geometry_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        sources: &crate::asset_sources::BuildMaterialSources,
        report: &mut Report,
        control: &Control,
    ) -> Result<PreparedWorld<'a>, String> {
        Self::prepare_geometry_controlled(
            vmf,
            fs,
            report,
            control,
            GeometryScope::Collision,
            Some(sources),
        )
    }

    pub fn prepare_terrain_collision_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        report: &mut Report,
        control: &Control,
    ) -> Result<PreparedWorld<'a>, String> {
        Self::prepare_geometry_controlled(
            vmf,
            fs,
            report,
            control,
            GeometryScope::TerrainCollision,
            None,
        )
    }

    fn prepare_geometry_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        report: &mut Report,
        control: &Control,
        scope: GeometryScope,
        material_sources: Option<&crate::asset_sources::BuildMaterialSources>,
    ) -> Result<PreparedWorld<'a>, String> {
        control.checkpoint()?;
        vmf.validate_ids().map_err(|error| error.to_string())?;
        let mut map = Self::empty(fs, Requirements::GeometrySemantics);
        if let Some(sources) = material_sources {
            map.materials =
                Materials::with_build_sources(fs, Requirements::GeometrySemantics, sources);
        }
        map.add_world(vmf);
        let mut source_sides = std::collections::BTreeMap::new();
        let mut displacements = Vec::new();
        let mut terrain_surfaces = Vec::new();
        let mut terrain_bounds = terrain::Bounds::default();
        let sources = vmf
            .world
            .solids
            .iter()
            .map(|solid| (map_core::ObjectId::Solid(solid.id), solid, 0))
            .chain(
                vmf.entities
                    .iter()
                    .filter(|entity| !entity.hidden && map_core::brush::is_detail(entity))
                    .flat_map(|entity| {
                        entity.solids.iter().map(move |solid| {
                            (
                                map_core::ObjectId::Entity(entity.id),
                                solid,
                                contents::DETAIL,
                            )
                        })
                    }),
            );
        for (owner, solid, extra_contents) in sources.filter(|(_, solid, _)| !solid.hidden) {
            control.checkpoint()?;
            let terrain = solid.sides.iter().any(|side| side.displacement.is_some());
            if scope == GeometryScope::TerrainCollision && !terrain {
                continue;
            }
            if scope == GeometryScope::World && terrain {
                if let Some(geometry) = origins::checked_geometry(solid, report) {
                    terrain_bounds.add(owner, solid, &geometry, control)?;
                    displacements.push(UnsupportedBrush {
                        owner,
                        solid: solid.id,
                        bounds: None,
                    });
                }
                continue;
            }
            map.add_brush(solid, 0, extra_contents, None, report, control)?;
            if report.has_errors() {
                return Err(
                    "World geometry preparation reported invalid structural geometry".into(),
                );
            }
            for side in &solid.sides {
                source_sides.insert(
                    side.id,
                    RootSide {
                        owner,
                        solid: solid.id,
                        side: side.id,
                    },
                );
            }
        }
        if scope != GeometryScope::World {
            map.connect_terrain(report, control)?;
        } else {
            let prepared = terrain_bounds.finish(control)?;
            for displacement in &mut displacements {
                displacement.bounds = prepared.bounds.get(&displacement.solid).copied();
            }
            terrain_surfaces = prepared.surfaces;
        }
        if report.has_errors() {
            return Err("World geometry preparation reported invalid structural geometry".into());
        }
        Ok(PreparedWorld {
            map,
            source_sides,
            displacements,
            terrain_surfaces,
        })
    }

    pub fn load(vmf: &Vmf, fs: &'a GameFs, report: &mut Report) -> Result<Self, String> {
        Self::load_controlled(vmf, fs, report, &Control::default())
    }

    pub fn load_controlled(
        vmf: &Vmf,
        fs: &'a GameFs,
        report: &mut Report,
        control: &Control,
    ) -> Result<Self, String> {
        Self::load_with_options(vmf, fs, report, control, LoadOptions::default())
    }

    pub(crate) fn load_with_options(
        vmf: &Vmf,
        fs: &'a GameFs,
        report: &mut Report,
        control: &Control,
        options: LoadOptions<'_>,
    ) -> Result<Self, String> {
        control.checkpoint()?;
        let mut map = Self::empty(fs, Requirements::Compile);
        if let Some(cuts) = options.liquid_cuts {
            map.split_liquid_sides.clone_from(cuts.split_sides());
        }
        if let Some(sources) = options.material_sources {
            map.materials = Materials::with_build_sources(fs, Requirements::Compile, sources);
            if options.brush_texture_shadows {
                map.terrain_materials = Some(terrain::MaterialPolicy::new(sources));
            }
        }
        if let Some(mode) = options.prop_sources {
            map.materials.track_prop_lighting_sources(mode)?;
        }
        if let Err(error) = vmf.validate_ids() {
            report
                .diagnostics
                .push(Diagnostic::error(error.to_string(), None, None));
            return Ok(map);
        }
        let ordering = map_core::instance_order::read(vmf)?;
        let origin_custody = ordering
            .iter()
            .flat_map(|ordering| &ordering.origin_custody)
            .map(|custody| (custody.entity, custody))
            .collect::<HashMap<_, _>>();
        map.add_world(vmf);

        let mut hidden = 0;
        let mut occluders = Vec::with_capacity(vmf.entities.len().min(bsp::MAX_OCCLUDERS));
        for solid in &vmf.world.solids {
            control.checkpoint()?;
            if solid.hidden {
                hidden += 1;
                continue;
            }
            let top = options
                .liquid_cuts
                .and_then(|cuts| cuts.submerged_top(solid.id));
            map.add_brush(solid, 0, 0, top, report, control)?;
        }

        for entity in &vmf.entities {
            control.checkpoint()?;
            if entity.hidden {
                hidden += 1;
                continue;
            }
            if let Some(diagnostic) = unresolved_instance_diagnostic(entity) {
                report.diagnostics.push(diagnostic);
                continue;
            }
            let classname = entity.classname().unwrap_or("").to_owned();
            let object = format!("entity:{}", entity.id);
            if entity.properties.get("origin").is_some()
                && !entity.origin().is_some_and(within_compile_bounds)
            {
                report.diagnostics.push(bounds_error(object));
                continue;
            }
            if classname.eq_ignore_ascii_case("env_cubemap") {
                map.add_cubemap(entity, report);
                continue;
            }
            if classname.eq_ignore_ascii_case("func_viscluster") {
                crate::visclusters::load(&mut map, entity, report, control)?;
                continue;
            }
            if classname.eq_ignore_ascii_case("func_occluder") {
                if let Some(input) = map.add_occluder(entity, occluders.len(), report, control)? {
                    occluders.push(input);
                }
                continue;
            }
            if map_core::light::is_not_compiled_as_entity(&classname) {
                continue;
            }
            if map_core::brush::is_detail(entity) {
                for solid in entity.solids.iter().filter(|s| !s.hidden) {
                    control.checkpoint()?;
                    map.add_brush(solid, 0, contents::DETAIL, None, report, control)?;
                }
                continue;
            }
            if classname.eq_ignore_ascii_case("func_areaportal")
                || classname.eq_ignore_ascii_case("func_areaportalwindow")
            {
                map.add_areaportal(entity, report, control)?;
                continue;
            }
            if unsupported_entity_class(&classname) {
                report.diagnostics.push(Diagnostic::warning(
                    format!("{classname} is not compiled yet and was left out"),
                    Some(object),
                    entity.origin(),
                ));
                continue;
            }
            if let Some(message) = map_core::checks::door_collision_warning(entity) {
                report.diagnostics.push(Diagnostic::warning(
                    message,
                    Some(object),
                    entity.origin(),
                ));
            }
            let water_travel = if let Some(kind) = crate::water_analog::declared(entity) {
                let Some(travel) = crate::water_analog::admit_source(entity, kind, report) else {
                    continue;
                };
                Some(travel)
            } else {
                None
            };
            let mut origins = map.prepare_origins(entity, report, control)?;
            if let Some(custody) = origin_custody.get(&entity.id) {
                let pivot = crate::instances::validate_origin_custody(entity, &origins, custody)
                    .map_err(|error| format!("Brush model entity {}: {error}", entity.id))?;
                origins.position = Some(origins::native_position(pivot)?);
            }
            let index = map.entities.len();
            let mut properties: Vec<(String, String)> = entity
                .properties
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            if entity.solids.iter().any(|solid| !solid.hidden)
                && let Some(origin) = origins.position
            {
                properties.retain(|(key, _)| key != "origin");
                properties.push(("origin".into(), source_formats::vmf::format_vec3(origin)));
            }
            properties.push(("hammerid".into(), entity.id.to_string()));
            for connection in entity.connections.iter().flatten() {
                properties.push((connection.output.clone(), connection.value.clone()));
            }
            map.entities.push(MapEntity {
                id: entity.id,
                classname,
                properties,
                brushes: Vec::new(),
                origin: origins.position,
            });
            for solid in entity.solids.iter().filter(|s| !s.hidden) {
                control.checkpoint()?;
                if !origins.volumes.contains(&solid.id) {
                    map.add_brush(solid, index, 0, None, report, control)?;
                }
            }
            if !origins.volumes.is_empty() {
                let entity = &map.entities[index];
                report.diagnostics.push(if entity.brushes.is_empty() {
                    Diagnostic::error("An origin brush requires compiled brush geometry in the same runtime entity", Some(format!("entity:{}", entity.id)), entity.origin)
                } else {
                    Diagnostic::info("Consumed origin brush; remaining geometry uses the entity pivot", Some(format!("entity:{}", entity.id)), entity.origin)
                });
            }
            if let Some(travel) = water_travel {
                crate::water_analog::admit_carrier(&mut map, index, travel, report);
            } else {
                crate::water::admit_model(&map, index, report);
            }
        }
        crate::water_analog::check_inputs(&map, vmf, report, control)?;
        map.finalize_occluders(occluders, report, control)?;
        crate::areas::windows::validate(&map, report, control)?;
        crate::water::prepare_materials(&mut map, report, control)?;
        crate::overlays::load(vmf, &mut map, report, control)?;
        if !map.cubemaps.is_empty() {
            report.diagnostics.push(Diagnostic::warning(
                "Cubemap sample records compiled; enable Generate reflections in Build settings for reflection material binding and texture capture. Sample records alone contain no captured textures",
                None,
                None,
            ));
        }
        if hidden > 0 {
            report.diagnostics.push(Diagnostic::info(
                format!("{hidden} hidden objects were not compiled"),
                None,
                None,
            ));
        }
        Ok(map)
    }

    fn add_brush(
        &mut self,
        solid: &Solid,
        entity: usize,
        extra_contents: i32,
        submerged: Option<(&Side, &map_core::Face)>,
        report: &mut Report,
        control: &Control,
    ) -> Result<(), String> {
        let object = format!("solid:{}", solid.id);
        let Some(mut geometry) = origins::checked_geometry(solid, report) else {
            return Ok(());
        };
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            return self.add_terrain(solid, &geometry, entity, extra_contents, report, control);
        }
        if self.origin_material(solid, control)? {
            report.diagnostics.push(Diagnostic::error("Origin brushes must belong to a runtime brush entity; world and func_detail origins are unsupported", Some(object), Some(geometry.center())));
            return Ok(());
        }
        let world_center = geometry.center();
        let origin = self.entities[entity].origin.unwrap_or(DVec3::ZERO);
        if origin != DVec3::ZERO {
            geometry.mins -= origin;
            geometry.maxs -= origin;
            if !within_compile_bounds(geometry.mins) || !within_compile_bounds(geometry.maxs) {
                report.diagnostics.push(Diagnostic::error(format!("Brush model local coordinates exceed ±{MAX_COMPILE_COORD} units; move the entity pivot closer to its brushes"), Some(object), Some(world_center)));
                return Ok(());
            }
            for face in &mut geometry.faces {
                control.checkpoint()?;
                face.plane.dist -= face.plane.normal.dot(origin);
                for point in &mut face.vertices {
                    *point -= origin;
                }
            }
        }

        let mut sides = Vec::with_capacity(geometry.faces.len() + 6);
        let mut composition = BrushContents::default();
        let mut submerged_top = None;
        let faces = geometry
            .faces
            .iter()
            .map(|face| (&solid.sides[face.side], face, false));
        let top = submerged.map(|(side, face)| (side, face, true));
        for (side, face, is_submerged) in faces.chain(top) {
            control.checkpoint()?;
            let material = self.materials.load(&side.material)?;
            let info = self.materials.get(material);
            composition.add(info);
            let visible = info.draws;
            self.unsupported_material_warning(material, solid.id, side.id, world_center, report);
            let plane = if is_submerged {
                let Plane { normal, dist } = face.plane;
                self.planes
                    .find_auxiliary_checked::<String>(normal, dist, |p| {
                        Ok(p.normal == normal && p.dist == dist)
                    })?
            } else {
                support::find_authored(&mut self.planes, &geometry, face, control)?
            };
            let Some(plane) = plane else {
                report.diagnostics.push(Diagnostic::error(
                    "cannot preserve authored BSP plane support; simplify this brush",
                    Some(object),
                    Some(world_center),
                ));
                return Ok(());
            };
            if self.planes.len() > bsp::MAX_POINT_LEAF_RECORDS {
                report.diagnostics.push(Diagnostic::error(
                    "BSP collision plane limit exceeded; reduce map geometry",
                    Some(object),
                    Some(world_center),
                ));
                return Ok(());
            }
            let texinfo = self.texinfo(side, material, origin)?;
            let mapped = MapSide {
                source_id: Some(side.id),
                plane,
                material,
                texinfo,
                smoothing_groups: side.smoothing_groups.unwrap_or(0),
                winding: Some(Winding(face.vertices.clone())),
                bevel: false,
                visible,
            };
            if is_submerged {
                submerged_top = Some(mapped);
            } else {
                sides.push(mapped);
            }
        }
        if composition.hint {
            if let Err(error) =
                crate::hints::collect(self, solid.id, entity, extra_contents, &sides)
            {
                report
                    .diagnostics
                    .push(Diagnostic::error(error, Some(object), Some(world_center)));
            }
            return Ok(());
        }
        let mut brush_contents = match composition.resolve(extra_contents) {
            Ok(contents) => contents,
            Err(reason) => {
                report.diagnostics.push(Diagnostic::error(
                    reason,
                    Some(object),
                    Some(world_center),
                ));
                return Ok(());
            }
        };
        if extra_contents & contents::AREAPORTAL != 0 {
            brush_contents = contents::AREAPORTAL;
            for side in &mut sides {
                side.visible = false;
            }
        }
        if brush_contents == 0 {
            report.diagnostics.push(Diagnostic::warning(
                "brush has only skip/fog surfaces and no compiled contents; brush left out",
                Some(object),
                Some(world_center),
            ));
            return Ok(());
        }
        if brush_contents & contents::AREAPORTAL != 0 && extra_contents & contents::AREAPORTAL == 0
        {
            report.diagnostics.push(Diagnostic::warning(
                "areaportal material requires func_areaportal; world brush left out",
                Some(object),
                Some(world_center),
            ));
            return Ok(());
        }
        brush_contents |= extra_contents;

        let side_budget = bsp::MAX_BRUSH_SIDES - self.brush_side_count;
        for (kind, count, limit) in [
            ("brushes", self.brushes.len() + 1, bsp::MAX_BRUSHES),
            (
                "brush sides including bevels",
                self.brush_side_count + sides.len(),
                bsp::MAX_BRUSH_SIDES,
            ),
        ] {
            if let Err(error) = crate::emit::check_count(kind, count, limit) {
                report.diagnostics.push(Diagnostic::error(
                    format!("{error} Reduce collision geometry."),
                    Some(object),
                    Some(world_center),
                ));
                return Ok(());
            }
        }
        if extra_contents & contents::AREAPORTAL == 0
            && let Err(error) = bevels::add(
                &mut sides,
                &mut self.planes,
                &geometry,
                side_budget,
                control,
            )
        {
            match error {
                bevels::Error::Cancelled(message) => return Err(message),
                bevels::Error::Limit(message) | bevels::Error::Invalid(message) => {
                    report.diagnostics.push(Diagnostic::error(
                        message,
                        Some(object),
                        Some(world_center),
                    ));
                    return Ok(());
                }
            }
        }

        let index = self.brushes.len();
        self.brush_side_count += sides.len();
        self.brushes.push(MapBrush {
            id: solid.id,
            entity,
            contents: brush_contents,
            sides,
            submerged_top,
            mins: geometry.mins,
            maxs: geometry.maxs,
        });
        self.entities[entity].brushes.push(index);
        Ok(())
    }

    fn unsupported_material_warning(
        &mut self,
        material: usize,
        solid: u32,
        side: u32,
        position: DVec3,
        report: &mut Report,
    ) {
        let info = self.materials.get(material);
        if info.unsupported_flags.is_empty() {
            return;
        }
        let entry = self
            .unsupported_materials
            .entry(material)
            .or_insert_with(|| {
                let diagnostic = report.diagnostics.len();
                report.diagnostics.push(Diagnostic::warning(
                    String::new(),
                    Some(format!("solid:{solid}")),
                    Some(position),
                ));
                UnsupportedMaterialDiagnostic {
                    diagnostic,
                    brushes: 0,
                    sides: 0,
                    last_brush: solid,
                    examples: Vec::new(),
                }
            });
        entry.sides += 1;
        if entry.brushes == 0 || entry.last_brush != solid {
            entry.brushes += 1;
            entry.last_brush = solid;
            if entry.examples.len() < MAX_UNSUPPORTED_MATERIAL_EXAMPLES {
                if !entry.examples.is_empty() {
                    report.diagnostics.push(Diagnostic::info(
                        format!("Additional source example for material {} with unsupported compile flags: side:{side}", info.name),
                        Some(format!("solid:{solid}")),
                        Some(position),
                    ));
                }
                entry.examples.push((solid, side));
            }
        }
        let examples = entry
            .examples
            .iter()
            .map(|(solid, side)| format!("solid:{solid} side:{side}"))
            .collect::<Vec<_>>()
            .join(", ");
        report.diagnostics[entry.diagnostic].message = format!(
            "material {} uses unsupported compile flags {}; output may be incomplete; affected {} source brush occurrences ({} sides), showing {} source examples: {examples}",
            info.name,
            info.unsupported_flags.join(", "),
            entry.brushes,
            entry.sides,
            entry.examples.len(),
        );
    }

    fn add_areaportal(
        &mut self,
        entity: &Entity,
        report: &mut Report,
        control: &Control,
    ) -> Result<(), String> {
        let solids = entity
            .solids
            .iter()
            .filter(|solid| !solid.hidden)
            .take(crate::areas::MAX_PORTAL_BRUSHES + 1)
            .collect::<Vec<_>>();
        if solids.is_empty() {
            return Ok(());
        }
        if solids.len() > crate::areas::MAX_PORTAL_BRUSHES {
            report.diagnostics.push(Diagnostic::error(
                format!(
                    "Areaportal controllers support at most {} visible convex brushes",
                    crate::areas::MAX_PORTAL_BRUSHES
                ),
                Some(format!("entity:{}", entity.id)),
                entity.origin(),
            ));
            return Ok(());
        }
        if self.area_portals.len() >= bsp::MAX_AREA_PORTAL_KEY {
            report.diagnostics.push(Diagnostic::error(
                format!("Areaportals support at most {} controllers in a map (the CS:S network control limit)", bsp::MAX_AREA_PORTAL_KEY),
                Some(format!("entity:{}", entity.id)),
                entity.origin(),
            ));
            return Ok(());
        }
        let index = self.entities.len();
        let mut properties = entity
            .properties
            .iter()
            .filter(|(key, _)| {
                !key.eq_ignore_ascii_case("model")
                    && !key.eq_ignore_ascii_case("portalnumber")
                    && !key.eq_ignore_ascii_case("PortalVersion")
                    && !key.eq_ignore_ascii_case("classname")
            })
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect::<Vec<_>>();
        properties.push(("hammerid".into(), entity.id.to_string()));
        properties.push(("PortalVersion".into(), "1".into()));
        let window = entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("func_areaportalwindow"));
        let classname = if window {
            "func_areaportalwindow"
        } else {
            "func_areaportal"
        };
        properties.push(("classname".into(), classname.into()));
        if window {
            crate::areas::windows::normalize(&mut properties, entity.id, report);
        }
        for connection in entity.connections.iter().flatten() {
            properties.push((connection.output.clone(), connection.value.clone()));
        }
        self.entities.push(MapEntity {
            id: entity.id,
            classname: classname.into(),
            properties,
            brushes: Vec::new(),
            origin: None,
        });
        let mut brushes = Vec::with_capacity(solids.len());
        for solid in solids {
            control.checkpoint()?;
            let brush = self.brushes.len();
            self.add_brush(solid, 0, contents::AREAPORTAL, None, report, control)?;
            if self.brushes.len() != brush {
                brushes.push(brush);
            } else if !report.has_errors() {
                report.diagnostics.push(Diagnostic::error("Areaportal brush could not be compiled; use a convex volume without hint, origin or displacement tooling", Some(format!("solid:{}", solid.id)), entity.origin()));
            }
        }
        if !brushes.is_empty() {
            self.area_portals.push(crate::areas::PortalBrush {
                entity: index,
                brushes,
            });
        }
        Ok(())
    }

    fn texinfo(&mut self, side: &Side, material: usize, origin: DVec3) -> Result<usize, String> {
        let flags = self.materials.get(material).surface;
        let texdata = self.texture_data(material);
        let [texture_vecs, lightmap_vecs] = native_side_projections(side, origin)?;
        let info = bsp::TexInfo {
            texture_vecs,
            lightmap_vecs,
            flags,
            texdata: texdata as i32,
        };
        Ok(self.texinfos.add(info))
    }

    pub(crate) fn texture_data(&mut self, material: usize) -> usize {
        match self.texdata.iter().position(|&m| m == material) {
            Some(i) => i,
            None => {
                self.texdata.push(material);
                self.texdata.len() - 1
            }
        }
    }

    pub(crate) fn model_bounds(&self, entity: usize) -> (DVec3, DVec3) {
        let mut bounds = self.entities[entity].brushes.iter().fold(
            (DVec3::MAX, DVec3::MIN),
            |(lo, hi), &index| {
                (
                    lo.min(self.brushes[index].mins),
                    hi.max(self.brushes[index].maxs),
                )
            },
        );
        if entity == 0 {
            for point in self
                .terrains
                .iter()
                .flat_map(|terrain| &terrain.mesh.positions)
            {
                bounds = (bounds.0.min(*point), bounds.1.max(*point));
            }
        }
        bounds
    }
}
