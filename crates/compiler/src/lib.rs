//! Compiles VMF brush maps into Source engine BSP files.

mod areas;
pub mod asset_sources;
mod brush_model_pose;
mod brush_shadow_casters;
mod bsp_size;
pub mod control;
mod cordons;
pub mod cubemap_assets;
pub mod decals;
mod detail_props;
mod emit;
pub mod entity_origins;
mod exact;
pub mod face_origins;
pub mod faces;
mod hints;
pub mod instances;
pub mod lighting;
mod lighting_origins;
pub mod map;
pub mod materials;
mod overlays;
mod pak_limits;
pub mod physics;
pub mod planes;
pub mod portable;
pub mod portals;
mod postprocess;
pub mod prop_lighting_assets;
mod publication;
pub mod radar;
mod sky_areas;
pub mod sky_assets;
pub mod sky_region;
pub mod static_prop_assets;
pub mod static_prop_origins;
pub mod static_props;
mod terrain_lighting;
pub mod tree;
mod visclusters;
mod visibility;
pub mod visibility_inspection;
pub mod vscripts;
mod water;
mod water_analog;
pub mod water_assets;
pub mod water_dependencies;
pub mod winding;
pub mod world_light_origins;

use std::io::Write;
use std::time::{Duration, Instant};
use std::{io, path::Path};

use glam::DVec3;
use source_formats::bsp::{self, Bsp};
use source_formats::gamefs::GameFs;
use source_formats::vmf::Vmf;

pub use brush_model_pose::{
    initial_brush_model_transforms, initial_brush_model_transforms_controlled,
};
pub use control::{Control, Stage};
pub use cordons::{RegionSummary, region_bounds};
pub use cubemap_assets::{CompileContext, CubemapAssetManifest, CubemapAssetPhase};
pub use cubemap_assets::{
    finalize_reflections, finalize_reflections_with_capture, inspect_cubemap_bindings,
    read_generated_cubemaps, rebase_generated_cubemaps, verify_generated_cubemaps,
};
pub use detail_props::{
    GENERATED_DETAIL_LIGHTING_TINT_KEY, MAX_GENERATED_DETAIL_DICTIONARY_BYTES,
    generated_detail_dictionary_path, parse_generated_detail_dictionary,
    sprite_atlas_texture as detail_sprite_atlas_texture, validate_generated_detail_lighting_tint,
    validate_sprite_atlas_texture as validate_detail_sprite_atlas_texture,
};
pub use lighting::emission::{
    MATERIAL_EMISSION_EXACT_VISIBILITY_KEY, MATERIAL_EMISSION_FILE_KEY,
    MATERIAL_EMISSION_NATIVE_DIRECT_KEY, MAX_MATERIAL_EMISSION_FILE_PATH_BYTES,
    MaterialEmissionStats, is_material_emission_exact_visibility_key, is_material_emission_key,
    is_material_emission_native_direct_key, material_emission_exact_visibility,
    material_emission_exact_visibility_field, material_emission_file_field,
    material_emission_native_direct, material_emission_native_direct_field,
    validate_material_emission_exact_visibility, validate_material_emission_file,
    validate_material_emission_native_direct,
};
pub use lighting::load_prop_vertex_material;
pub use map::validate_pool_brush;
pub use map_core::liquid::{
    DEFAULT_WATER_DAMPING, MAX_WATER_CURRENT_SPEED, MAX_WATER_CURRENT_VALUE_BYTES,
    MAX_WATER_DAMPING, MAX_WATER_DAMPING_VALUE_BYTES, WATER_CURRENT_COMPONENTS,
    WATER_CURRENT_VELOCITY_KEY, WATER_DAMPING_KEY, validate_water_current_velocity,
    validate_water_damping,
};
pub use portals::Leak;
pub use postprocess::{
    PostprocessExecution, PostprocessOrder, PostprocessPlan, PostprocessReport, PostprocessStage,
    PostprocessStatus, PostprocessStep,
};
pub use publication::{FileIdentity, FileStamp, OutputLease, OutputLock};
pub use sky_assets::{SkyAssetManifest, SkyAssetPlan, read_packed_sky, verify_packed_sky};
pub use terrain_lighting::{
    NativeTerrainNormalInputs, TerrainLightingNormals, TerrainNormalInputs,
};
pub use water_analog::{WATER_ANALOG_CLASSNAME, WATER_ANALOG_DEFAULTS, WaterBox};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LightingMode {
    #[default]
    Fullbright,
    DirectLdr,
    DirectLdrHdr,
}

impl LightingMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fullbright => "fullbright",
            Self::DirectLdr => "direct_ldr",
            Self::DirectLdrHdr => "direct_ldr_hdr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fullbright => "Fullbright",
            Self::DirectLdr => "Direct LDR",
            Self::DirectLdrHdr => "Direct LDR + HDR",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Fullbright => "No lightmaps; useful for fast geometry checks.",
            Self::DirectLdr => {
                "Bakes static, switchable and animated point/spot lights, sun and sky on world brushes, brush entities and terrain, with directional normal-map lightmaps, shadows, scoped world/model brush smoothing and model ambient. Up to four diffuse bounces from world, terrain and eligible stationary Shadows Yes func_brush baked maps reach world, terrain, brush entities and opted-in prop vertices. Map reception preserves styles. Prop VHV stores a static style-0 base while supported point/spot styles remain native runtime direct lighting. Enable Bounce switchable lights onto models for an in-game point approximation of reflected light. Indexed ambient stays static. Moving, parented and unrequested brush-model sources remain unsupported. Eligible VHV static-prop sources require Reflect light from static props; other MDL sources remain unsupported. Prop lightmaps require static lighting within the model bounds."
            }
            Self::DirectLdrHdr => {
                "Bakes separate LDR and HDR lightmaps, world lights and model ambient, selecting each channel's authored light inputs. Sampling, diffuse bounces and brush smoothing apply to both channels within one shared work limit. Prop VHV stores style 0 while supported point/spot styles remain native runtime direct lighting. Enable Bounce switchable lights onto models for an in-game point approximation of reflected light. Indexed ambient stays static. Eligible stationary Shadows Yes root and assembled-child func_brush baked maps supply reflected light alongside world and terrain; moving, parented and unrequested brush-model sources remain unsupported. Eligible VHV static-prop sources require Reflect light from static props; other MDL sources remain unsupported. Empty HDR lighting, world-light or ambient data cannot activate native HDR. Runtime HDR depends on the game and hardware; Generate reflections captures both LDR and HDR cubemaps when enabled. HDR preview and exposure controls are available. Prop lightmaps require static lighting within the model bounds."
            }
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "fullbright" => Ok(Self::Fullbright),
            "direct_ldr" => Ok(Self::DirectLdr),
            "direct_ldr_hdr" => Ok(Self::DirectLdrHdr),
            _ => Err("Lighting must be fullbright, direct_ldr or direct_ldr_hdr".into()),
        }
    }

    pub const fn performs_lighting(self) -> bool {
        matches!(self, Self::DirectLdr | Self::DirectLdrHdr)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SkyQuality {
    #[default]
    Fast,
    Balanced,
    Detailed,
}

impl SkyQuality {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Detailed => "detailed",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast (32 directions)",
            Self::Balanced => "Balanced (128 directions)",
            Self::Detailed => "Detailed (512 directions)",
        }
    }
    pub fn directions(self) -> usize {
        match self {
            Self::Fast => 32,
            Self::Balanced => 128,
            Self::Detailed => 512,
        }
    }
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "fast" => Ok(Self::Fast),
            "balanced" => Ok(Self::Balanced),
            "detailed" => Ok(Self::Detailed),
            _ => Err("Sampling quality must be fast, balanced or detailed".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub lighting: LightingMode,
    pub terrain_lighting_normals: TerrainLightingNormals,
    pub physics: PhysicsMode,
    pub postprocess_order: PostprocessOrder,
    pub sky_quality: SkyQuality,
    pub lighting_work_limit: u64,
    pub visibility: VisibilityMode,
    pub bounces: u8,
    pub styled_model_bounces: bool,
    pub smoothing_angle: u8,
    pub generate_reflections: bool,
    pub reflection_bounces: u8,
    pub radar_overview: radar::Mode,
    pub pack_sky_assets: bool,
    pub pack_water_assets: bool,
    pub pack_static_prop_assets: bool,
    pub bake_static_prop_vertices: bool,
    pub reflect_static_props: bool,
    pub brush_texture_shadows: bool,
    pub colored_texture_shadows: bool,
    pub refine_ambient_probes: bool,
}

#[derive(Clone, Copy, Default)]
pub struct CompileResources<'a> {
    pub physics_engine_root: Option<&'a Path>,
    pub definitions: Option<&'a source_formats::fgd::Catalog>,
}

pub const MAX_BRUSH_SHADOW_SIDES: usize = 65_536;
pub const MAX_BRUSH_SHADOW_TEXTURE_SIZE: u32 = 4096;
pub const MAX_BRUSH_SHADOW_ALPHA_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_BRUSH_SHADOW_ASSET_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_BRUSH_SHADOW_MATERIAL_BYTES: usize = 64 * 1024;
pub const MAX_BRUSH_SHADOW_MATERIAL_LOOKUPS: usize = 65_536;
pub const MAX_BRUSH_SHADOW_TRANSFORM: f64 = 1024.0;

pub const MIN_LIGHTING_WORK_LIMIT: u64 = 1;
pub const DEFAULT_LIGHTING_WORK_LIMIT: u64 = 100_000_000_000;
pub const MAX_LIGHTING_WORK_LIMIT: u64 = 1_000_000_000_000;

pub fn validate_lighting_work_limit(value: u64) -> Result<u64, String> {
    if !(MIN_LIGHTING_WORK_LIMIT..=MAX_LIGHTING_WORK_LIMIT).contains(&value) {
        return Err(format!(
            "Lighting work limit must be between {MIN_LIGHTING_WORK_LIMIT} and {MAX_LIGHTING_WORK_LIMIT} work units"
        ));
    }
    Ok(value)
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lighting: LightingMode::default(),
            terrain_lighting_normals: TerrainLightingNormals::default(),
            physics: PhysicsMode::default(),
            postprocess_order: PostprocessOrder::default(),
            sky_quality: SkyQuality::default(),
            lighting_work_limit: DEFAULT_LIGHTING_WORK_LIMIT,
            visibility: VisibilityMode::default(),
            bounces: 0,
            styled_model_bounces: false,
            smoothing_angle: 0,
            generate_reflections: false,
            reflection_bounces: 1,
            radar_overview: radar::Mode::Off,
            pack_sky_assets: false,
            pack_water_assets: false,
            pack_static_prop_assets: false,
            bake_static_prop_vertices: false,
            reflect_static_props: false,
            brush_texture_shadows: false,
            colored_texture_shadows: false,
            refine_ambient_probes: false,
        }
    }
}

pub const MAX_LIGHT_BOUNCES: u8 = 4;
pub const STYLED_MODEL_BOUNCES_DESCRIPTION: &str = "The game uses point sources to approximate light reflected from map surfaces onto models as lights switch. \
    Baked ambient samples and static-prop vertex colors stay fixed. The editor preview does not show these changes. \
    The build fails if no switchable light reflects off the map or a source is unsupported.";
pub const MAX_REFLECTION_BOUNCES: u8 = 4;
pub const BOUNCE_LABELS: [&str; MAX_LIGHT_BOUNCES as usize + 1] = [
    "Direct only",
    "One diffuse bounce",
    "Two diffuse bounces",
    "Three diffuse bounces",
    "Four diffuse bounces",
];

pub fn bounce_label(count: u8) -> &'static str {
    BOUNCE_LABELS
        .get(usize::from(count))
        .copied()
        .unwrap_or("Unsupported bounce count")
}

impl Options {
    pub const fn supports_styled_model_bounces(self) -> bool {
        self.lighting.performs_lighting() && self.bounces > 0
    }

    pub fn requires_guarded_publication_for(self, vmf: &Vmf) -> bool {
        self.requires_guarded_publication()
            || vmf.assets.is_some()
            || vmf.solids().next().is_some()
            || instances::requires_source(vmf)
            || vmf.entities.iter().any(|entity| {
                !entity.hidden
                    && entity
                        .classname()
                        .is_some_and(|class| class.eq_ignore_ascii_case("prop_static"))
            })
    }

    pub const fn requires_guarded_publication(self) -> bool {
        self.generate_reflections
            || self.radar_overview.enabled()
            || self.pack_sky_assets
            || self.pack_water_assets
            || self.pack_static_prop_assets
            || self.bake_static_prop_vertices
            || self.reflect_static_props
            || self.styled_model_bounces
            || self.brush_texture_shadows
            || self.colored_texture_shadows
    }

    pub fn validate(self) -> Result<Self, String> {
        validate_lighting_work_limit(self.lighting_work_limit)?;
        self.radar_overview.validate()?;
        if self.terrain_lighting_normals == TerrainLightingNormals::NativeClient
            && !self.lighting.performs_lighting()
        {
            return Err(
                "Native client terrain normals require Direct LDR or Direct LDR + HDR lighting"
                    .into(),
            );
        }
        if self.reflect_static_props
            && (!self.lighting.performs_lighting() || !self.bake_static_prop_vertices)
        {
            return Err(
                "Reflect light from static props requires Bake static-prop vertex lighting and Direct LDR or Direct LDR + HDR lighting".into(),
            );
        }
        if self.refine_ambient_probes
            && (!self.lighting.performs_lighting() || self.sky_quality == SkyQuality::Fast)
        {
            return Err(
                "Ambient probe refinement requires Direct LDR or Direct LDR + HDR lighting and Balanced or Detailed sampling".into(),
            );
        }
        if self.colored_texture_shadows
            && (!self.lighting.performs_lighting() || !self.brush_texture_shadows)
        {
            return Err(
                "Colored texture shadows requires Brush texture shadows and Direct LDR or Direct LDR + HDR lighting".into(),
            );
        }
        if self.brush_texture_shadows && !self.lighting.performs_lighting() {
            return Err(
                "Brush texture shadows requires Direct LDR or Direct LDR + HDR lighting".into(),
            );
        }
        if self.bake_static_prop_vertices && !self.lighting.performs_lighting() {
            return Err(
                "Bake static-prop vertex lighting requires Direct LDR or Direct LDR + HDR lighting"
                    .into(),
            );
        }
        if self.generate_reflections && !self.lighting.performs_lighting() {
            return Err(
                "Generate reflections requires Direct LDR or Direct LDR + HDR lighting".into(),
            );
        }
        if !(1..=MAX_REFLECTION_BOUNCES).contains(&self.reflection_bounces) {
            return Err(format!(
                "Reflection bounces must be between 1 and {MAX_REFLECTION_BOUNCES}"
            ));
        }
        if self.bounces > MAX_LIGHT_BOUNCES {
            return Err(format!(
                "Light bounces must be between 0 and {MAX_LIGHT_BOUNCES}"
            ));
        }
        if self.styled_model_bounces && !self.supports_styled_model_bounces() {
            return Err(
                "Choose Direct LDR or Direct LDR + HDR and at least one diffuse bounce to enable Bounce switchable lights onto models".into(),
            );
        }
        if self.smoothing_angle > 90 {
            return Err("Brush smoothing angle must be a whole number from 0 to 90 degrees".into());
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityMode {
    #[default]
    Fast,
    Detailed,
}

impl VisibilityMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Detailed => "detailed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast (conservative)",
            Self::Detailed => "Detailed (portal clipping)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Fast => {
                "Quickly builds conservative visible and audible sets. Some hidden areas remain visible."
            }
            Self::Detailed => {
                "Clips sight volumes through portal paths to remove hidden areas. Uses up to eight CPU workers on larger maps. Invalid apertures and exceeded work/allocation budgets stop the build. Broader map coverage and overlapping occluder geometry remain under development."
            }
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "fast" => Ok(Self::Fast),
            "detailed" => Ok(Self::Detailed),
            _ => Err("Visibility must be fast or detailed".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicsMode {
    #[default]
    None,
    Engine,
}

impl PhysicsMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Engine => "engine",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "No physics bodies",
            Self::Engine => "CS:S engine physics",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::None => {
                "Keeps BSP brush hulls and static-prop asset collisions; omits compiled brush/fluid bodies."
            }
            Self::Engine => {
                "Adds world, clip, brush-model, water and terrain collision with world, terrain and brush-model material surfaces. Static props use model assets. Blended surfaces, density and compiler-derived masses remain unfinished."
            }
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "engine" => Ok(Self::Engine),
            _ => Err("Physics must be none or engine".into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticPositionSpace {
    Unspecified,
    World,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticCode {
    Leak,
    OriginInSolid,
    ReflectionsDisabled,
    InstanceName,
}

impl DiagnosticCode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Leak => "leak",
            Self::OriginInSolid => "origin_in_solid",
            Self::ReflectionsDisabled => "reflections_disabled",
            Self::InstanceName => "instance_name",
        }
    }

    pub fn group_title(self) -> &'static str {
        match self {
            Self::Leak => "The map leaks",
            Self::OriginInSolid => "Entities inside brushes",
            Self::ReflectionsDisabled => "Map reflections are not generated",
            Self::InstanceName => "Names of entities in instances",
        }
    }
}

/// A compile message tied to a map object (`solid:<id>` / `entity:<id>`)
/// and position where possible, so the editor and agents can act on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub code: Option<DiagnosticCode>,
    pub level: Level,
    pub message: String,
    pub object: Option<String>,
    pub position: Option<DVec3>,
    pub position_space: DiagnosticPositionSpace,
}

impl Diagnostic {
    pub fn info(
        message: impl Into<String>,
        object: Option<String>,
        position: Option<DVec3>,
    ) -> Self {
        Self {
            code: None,
            level: Level::Info,
            message: message.into(),
            object,
            position,
            position_space: DiagnosticPositionSpace::Unspecified,
        }
    }

    pub fn warning(
        message: impl Into<String>,
        object: Option<String>,
        position: Option<DVec3>,
    ) -> Self {
        Self {
            level: Level::Warning,
            ..Self::info(message, object, position)
        }
    }

    pub fn error(
        message: impl Into<String>,
        object: Option<String>,
        position: Option<DVec3>,
    ) -> Self {
        Self {
            level: Level::Error,
            ..Self::info(message, object, position)
        }
    }

    pub fn with_code(mut self, code: DiagnosticCode) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_world_position(mut self) -> Self {
        if self.position.is_some() {
            self.position_space = DiagnosticPositionSpace::World;
        }
        self
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub diagnostics: Vec<Diagnostic>,
}

impl Report {
    pub fn preparation_error(&self, stage: &str, error: String) -> String {
        match self
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.level == Level::Error)
        {
            Some(diagnostic) => match &diagnostic.object {
                Some(object) => format!("{stage} {object}: {}", diagnostic.message),
                None => format!("{stage}: {}", diagnostic.message),
            },
            None => format!("{stage} preparation: {error}"),
        }
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.level == Level::Error)
    }
}

#[derive(Debug, Default, serde::Serialize)]
pub struct HdrLightingStats {
    pub world_lights: usize,
    pub light_styles: usize,
    pub styled_faces: usize,
    pub light_style_maps: usize,
    pub lighting_faces: usize,
    pub lit_brush_models: usize,
    pub model_lighting_faces: usize,
    pub lightmap_samples: usize,
    pub lighting_bytes: usize,
    pub lighting_work: usize,
    pub ambient_samples: usize,
    pub ambient_bytes: usize,
    pub bounces: u8,
    pub bounce_rays: usize,
    pub bounce_samples: usize,
    pub bounce_work: usize,
    pub model_bounce_faces: usize,
    pub model_bounce_samples: usize,
    pub bump_faces: usize,
    pub bump_lightmaps: usize,
    pub map_data_present: bool,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Stats {
    pub postprocess: PostprocessReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radar_overview: Option<radar::Stats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material_emission: Option<MaterialEmissionStats>,
    pub brush_shadow_models: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<instances::InstanceStats>,
    pub compile_region: Option<RegionSummary>,
    pub lighting_mode: LightingMode,
    pub terrain_lighting_normals: TerrainLightingNormals,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terrain_normal_inputs: Option<TerrainNormalInputs>,
    pub hdr: Option<HdrLightingStats>,
    pub lighting_total_work: usize,
    pub lighting_progress: Option<lighting::LightingProgress>,
    pub bounces: u8,
    pub bounce_rays: usize,
    pub bounce_samples: usize,
    pub bounce_work: usize,
    pub model_bounce_faces: usize,
    pub model_bounce_samples: usize,
    pub bump_faces: usize,
    pub bump_lightmaps: usize,
    pub smoothed_faces: usize,
    pub smoothed_corners: usize,
    pub normal_work: usize,
    pub smoothing_angle: u8,
    pub physics_mode: PhysicsMode,
    pub visibility_mode: VisibilityMode,
    pub brushes: usize,
    pub nodes: usize,
    pub leaves: usize,
    pub faces: usize,
    pub models: usize,
    pub cubemap_samples: usize,
    pub occluders: usize,
    pub occluder_polygons: usize,
    pub occluder_vertex_refs: usize,
    pub static_props: usize,
    pub static_prop_models: usize,
    pub static_prop_leaf_refs: usize,
    pub detail_props: usize,
    pub detail_prop_models: usize,
    pub detail_prop_sprites: usize,
    pub prop_shadow_props: usize,
    pub prop_shadow_models: usize,
    pub prop_shadow_triangles: usize,
    pub prop_shadow_disabled: usize,
    pub prop_shadow_work: usize,
    pub prop_shadow_alpha_triangles: usize,
    pub prop_shadow_alpha_materials: usize,
    pub prop_shadow_alpha_textures: usize,
    pub prop_shadow_alpha_bytes: usize,
    pub displacements: usize,
    pub displacement_vertices: usize,
    pub displacement_triangles: usize,
    pub displacement_neighbor_pairs: usize,
    pub displacement_corner_neighbor_pairs: usize,
    pub displacement_mixed_power_pairs: usize,
    pub displacement_half_edge_pairs: usize,
    pub displacement_smoothing_overrides: usize,
    pub displacement_lod_disabled_vertices: usize,
    pub displacement_lod_snapped_vertices: usize,
    pub clusters: usize,
    pub visibility_solved_clusters: usize,
    pub viscluster_helpers: usize,
    pub viscluster_groups: usize,
    pub viscluster_grouped_leaves: usize,
    pub visibility_portals: usize,
    pub visibility_bytes: usize,
    pub visibility_work: usize,
    pub visibility_removed_pairs: usize,
    pub visibility_workers: usize,
    pub hint_surfaces: usize,
    pub hint_splits: usize,
    pub hint_priority_splits: usize,
    pub hint_work: usize,
    pub areas: usize,
    pub areaportals: usize,
    pub areaportal_windows: usize,
    pub areaportal_vertices: usize,
    pub overlays: usize,
    pub overlay_face_refs: usize,
    pub water_regions: usize,
    pub water_leaves: usize,
    pub sky_clusters: usize,
    pub world_lights: usize,
    pub switchable_light_groups: usize,
    pub light_styles: usize,
    pub styled_faces: usize,
    pub light_style_maps: usize,
    pub lighting_faces: usize,
    pub lit_brush_models: usize,
    pub model_lighting_faces: usize,
    pub lightmap_samples: usize,
    pub lighting_bytes: usize,
    pub lighting_work: usize,
    pub light_evaluations: usize,
    pub light_pvs_skipped: usize,
    pub light_range_skipped: usize,
    pub light_culling_work: usize,
    pub ambient_samples: usize,
    pub ambient_bytes: usize,
    pub physics_models: usize,
    pub physics_solids: usize,
    pub physics_convexes: usize,
    pub physics_bytes: usize,
    pub physics_fluids: usize,
    pub physics_mesh_triangles: usize,
    pub physics_surface_properties: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reflections: Option<ReflectionStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_assets: Option<PackedSkyStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water_assets: Option<PackedWaterStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub static_prop_assets: Option<PackedStaticPropStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prop_vertex_lighting: Option<PropVertexLightingStats>,
    #[serde(rename = "elapsed_ms", serialize_with = "serialize_elapsed")]
    pub elapsed: Duration,
}

#[derive(Debug, serde::Serialize)]
pub struct ReflectionStats {
    pub channel: &'static str,
    pub bounces: u8,
    pub verified_samples: usize,
    pub material_aliases: usize,
    pub packed_bytes: usize,
    pub capture_ms: u64,
    pub artifacts: std::path::PathBuf,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub capture_artifacts: Vec<std::path::PathBuf>,
}

#[derive(Debug, serde::Serialize)]
pub struct PackedSkyStats {
    pub family: String,
    pub channels: &'static str,
    pub files: usize,
    pub asset_bytes: usize,
}

#[derive(Debug, serde::Serialize)]
pub struct PackedWaterStats {
    pub roots: usize,
    pub channels: &'static str,
    pub files: usize,
    pub asset_bytes: usize,
}

#[derive(Debug, serde::Serialize)]
pub struct PackedStaticPropStats {
    pub models: usize,
    pub files: usize,
    pub asset_bytes: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PropVertexLightingStats {
    pub props: usize,
    pub models: usize,
    pub meshes: usize,
    pub vertices: usize,
    pub ldr_bytes: usize,
    pub hdr_bytes: usize,
    pub texel_props: usize,
    pub texel_bytes: usize,
    pub work: usize,
    pub asset_bytes: usize,
    pub reflected_source_props: usize,
    pub reflected_source_triangles: usize,
    pub reflected_source_vertices: usize,
}

fn serialize_elapsed<S: serde::Serializer>(
    elapsed: &Duration,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

#[derive(Debug)]
pub struct Output {
    pub visibility_inspection: Result<std::sync::Arc<visibility_inspection::Snapshot>, String>,
    pub world_light_origins: Option<std::sync::Arc<world_light_origins::WorldLightOrigins>>,
    pub static_prop_origins: Result<std::sync::Arc<static_prop_origins::StaticPropOrigins>, String>,
    pub face_origins: Result<std::sync::Arc<face_origins::FaceOrigins>, String>,
    pub instance_dependencies: Option<instances::DependencyGuard>,
    pub bsp: Option<Bsp>,
    pub report: Report,
    pub leak: Option<Leak>,
    pub stats: Stats,
    pub cubemap_assets: Option<CubemapAssetManifest>,
    reflection_bounces: u8,
    pub sky_assets: Option<SkyAssetPlan>,
    pub water_assets: Option<water_assets::WaterAssetPlan>,
    pub static_prop_assets: Option<static_prop_assets::StaticPropAssetPlan>,
    pub material_sources: Option<asset_sources::AssetSourceGuard>,
    pub static_prop_sources: Option<asset_sources::AssetSourceGuard>,
    pub prop_lighting_assets: Option<prop_lighting_assets::PropLightingPlan>,
}

#[derive(Debug)]
pub struct PreparedWrite {
    staged: source_formats::file_publication::StagedFile,
    destination: std::path::PathBuf,
    success: bool,
    instance_dependencies: Option<instances::DependencyGuard>,
    instance_output_stamp: Option<FileStamp>,
    prop_lighting_sources: Option<asset_sources::AssetSourceGuard>,
    material_sources: Option<asset_sources::AssetSourceGuard>,
    static_prop_sources: Option<asset_sources::AssetSourceGuard>,
}

#[derive(Debug)]
pub struct WriteReservation {
    staged: source_formats::file_publication::StagedFile,
    destination: source_formats::file_publication::BoundDestination,
    pointfile: source_formats::file_publication::BoundDestination,
    requested: std::path::PathBuf,
}

#[derive(Debug)]
pub struct PublicationReceipt {
    pub success: bool,
    pub publication: source_formats::file_publication::CommittedReceipt,
}

impl WriteReservation {
    pub fn new(path: &Path, control: &Control) -> io::Result<Self> {
        use source_formats::file_publication::{BoundDestination, Policy};
        control.checkpoint().map_err(io::Error::other)?;
        Self::for_destinations(
            BoundDestination::capture(path, Policy::ReplaceEntry)?,
            BoundDestination::capture(&path.with_extension("lin"), Policy::ReplaceEntry)?,
            control,
        )
    }

    pub fn for_destinations(
        destination: source_formats::file_publication::BoundDestination,
        pointfile: source_formats::file_publication::BoundDestination,
        control: &Control,
    ) -> io::Result<Self> {
        control.checkpoint().map_err(io::Error::other)?;
        destination.verify()?;
        pointfile.verify()?;
        if pointfile.authored_path() != destination.authored_path().with_extension("lin")
            || pointfile.physical_path() != destination.physical_path().with_extension("lin")
        {
            return Err(io::Error::other(
                "Pointfile destination must be derived from the admitted BSP destination",
            ));
        }
        let requested = destination.authored_path().to_owned();
        let staged = destination.stage()?;
        Ok(Self {
            staged,
            destination,
            pointfile,
            requested,
        })
    }
}

impl PreparedWrite {
    /// Publishes the staged snapshot with its retained dependency and feature guards.
    /// Full live-source validation requires caller-supplied checks through
    /// [`Self::commit_checked_with_receipt`].
    pub fn commit(self, control: &Control) -> io::Result<bool> {
        self.commit_receipt(control).map(|receipt| receipt.success)
    }

    pub fn commit_receipt(self, control: &Control) -> io::Result<PublicationReceipt> {
        if self.instance_dependencies.is_some() {
            let lease = OutputLease::acquire(&self.destination, control)?;
            return self.commit_checked_with_receipt(&lease, control, || Ok(()));
        }
        control.publish(|| {
            if let Some(sources) = &self.prop_lighting_sources {
                sources.verify_metadata()?;
            }
            if let Some(sources) = &self.material_sources {
                sources.verify_metadata()?;
            }
            if let Some(sources) = &self.static_prop_sources {
                sources.verify_metadata()?;
            }
            self.staged.commit().map(|publication| PublicationReceipt {
                success: self.success,
                publication,
            })
        })
    }

    /// Publishes with retained guards and the leased destination identity check.
    /// The lease covers the destination only; see [`Self::commit_checked_with_receipt`]
    /// for caller-supplied live-source validation.
    pub fn commit_checked(self, lease: &OutputLease, control: &Control) -> io::Result<bool> {
        self.commit_checked_with(lease, control, || Ok(()))
    }

    /// Applies [`Self::commit_checked_with_receipt`]'s validation and returns its
    /// success flag.
    pub fn commit_checked_with(
        self,
        lease: &OutputLease,
        control: &Control,
        validate: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<bool> {
        self.commit_checked_with_receipt(lease, control, validate)
            .map(|receipt| receipt.success)
    }

    /// Publishes under `lease` after `validate` succeeds inside the publication gate.
    /// Retained dependency and feature guards and the leased destination are also
    /// checked. The lease covers destination identity, not full live-source authority.
    ///
    /// The caller must establish that map/asset sources still match the build and
    /// that document, content, settings and additional destination preconditions
    /// remain valid, supplying their final checks through `validate`. See
    /// [`asset_sources::capture_output_asset_source_guard`] for asset guards and
    /// [`Output::prepare_write_reserved`] for reservation ordering.
    pub fn commit_checked_with_receipt(
        self,
        lease: &OutputLease,
        control: &Control,
        validate: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<PublicationReceipt> {
        if let Some(dependencies) = &self.instance_dependencies {
            dependencies.verify(control)?;
        }
        control.publish(|| {
            if let Some(dependencies) = &self.instance_dependencies {
                dependencies.verify_metadata()?;
            }
            if let Some(stamp) = &self.instance_output_stamp {
                stamp.verify_lease(lease)?;
            }
            validate()?;
            if let Some(sources) = &self.prop_lighting_sources {
                sources.verify_metadata()?;
            }
            if let Some(sources) = &self.material_sources {
                sources.verify_metadata()?;
            }
            if let Some(sources) = &self.static_prop_sources {
                sources.verify_metadata()?;
            }
            lease.verify_commit(&self.destination)?;
            self.staged.commit().map(|publication| PublicationReceipt {
                success: self.success,
                publication,
            })
        })
    }
}

impl Output {
    pub(crate) fn static_prop_source_guard(
        &self,
    ) -> io::Result<Option<&asset_sources::AssetSourceGuard>> {
        if self.stats.static_props > 0 && self.static_prop_sources.is_none() {
            return Err(io::Error::other(
                "Static-prop output is missing its original asset source guard",
            ));
        }
        Ok(self.static_prop_sources.as_ref())
    }

    /// Publishes through [`Self::write_controlled`] with a default [`Control`].
    pub fn write(&self, path: &Path) -> io::Result<bool> {
        self.write_controlled(path, &Control::default())
    }

    /// Publishes the owned BSP or leak snapshot with applicable retained feature guards.
    /// These guards can reject source changes, but do not establish complete current
    /// map, asset-source or settings identity. For live-source publication, use
    /// [`Self::prepare_write_reserved`] and [`PreparedWrite::commit_checked_with_receipt`].
    pub fn write_controlled(&self, path: &Path, control: &Control) -> io::Result<bool> {
        match self.prepare_write_controlled(path, control)? {
            Some(prepared) => prepared.commit(control),
            None => Ok(false),
        }
    }

    /// Stages under [`Self::prepare_write_reserved`]'s snapshot and guard contract,
    /// creating a reservation here. Use that method with an early reservation when
    /// the output lies within observed source lookup roots.
    pub fn prepare_write_controlled(
        &self,
        path: &Path,
        control: &Control,
    ) -> io::Result<Option<PreparedWrite>> {
        control.checkpoint().map_err(io::Error::other)?;
        if self.bsp.is_none()
            && self.leak.is_none()
            && self.cubemap_assets.is_none()
            && self.sky_assets.is_none()
            && self.water_assets.is_none()
            && self.static_prop_assets.is_none()
            && self.prop_lighting_assets.is_none()
        {
            return Ok(None);
        }
        self.prepare_write_reserved(WriteReservation::new(path, control)?, control)
    }

    /// Stages the owned BSP or leak snapshot with applicable retained feature guards.
    /// No complete current GameFs/source context is supplied here; live-source
    /// publication requires [`PreparedWrite::commit_checked_with_receipt`]'s checks.
    ///
    /// When the output lies within observed source lookup roots, create `reservation`
    /// before collecting sources and capturing guards. Staging-file creation changes
    /// directory metadata; reusing the early reservation preserves the original
    /// source-directory observations.
    pub fn prepare_write_reserved(
        &self,
        reservation: WriteReservation,
        control: &Control,
    ) -> io::Result<Option<PreparedWrite>> {
        control.checkpoint().map_err(io::Error::other)?;
        let path = reservation.destination.physical_path();
        let instance_output_stamp = self
            .instance_dependencies
            .as_ref()
            .map(|_| {
                let (requested, destination) = if self.bsp.is_none() && self.leak.is_some() {
                    (
                        reservation.requested.with_extension("lin"),
                        path.with_extension("lin"),
                    )
                } else {
                    (reservation.requested.clone(), path.to_owned())
                };
                let stamp = FileStamp::capture(&requested)?;
                stamp.verify_path(&destination)?;
                Ok::<_, io::Error>(stamp)
            })
            .transpose()?;
        if let Some(dependencies) = &self.instance_dependencies {
            dependencies.verify(control)?;
        }
        if self
            .cubemap_assets
            .as_ref()
            .is_some_and(|assets| assets.phase != CubemapAssetPhase::Verified)
        {
            return Err(io::Error::other(
                "Reflection assets are pending native capture; no BSP can be published",
            ));
        }
        if let Some(assets) = &self.cubemap_assets {
            let bsp = self
                .bsp
                .as_ref()
                .ok_or_else(|| io::Error::other("Verified reflection output has no BSP"))?;
            if self.report.has_errors() {
                return Err(io::Error::other(
                    "Reflection build diagnostics contain errors",
                ));
            }
            cubemap_assets::verify_generated_cubemaps(bsp, assets, control)?;
            let destination = CompileContext::from_output(path).map_err(io::Error::other)?;
            if destination.namespace() != assets.namespace {
                return Err(io::Error::other(
                    "Reflection output basename differs from its verified asset namespace",
                ));
            }
        }
        if let Some(plan) = &self.sky_assets {
            let bsp = self
                .bsp
                .as_ref()
                .ok_or_else(|| io::Error::other("Packed sky output has no BSP"))?;
            if self.report.has_errors() {
                return Err(io::Error::other(
                    "Packed sky build diagnostics contain errors",
                ));
            }
            verify_packed_sky(bsp, &plan.manifest(), control)?;
        }
        if let Some(plan) = &self.water_assets {
            if self.material_sources.is_none() {
                return Err(io::Error::other(
                    "Packed Water output is missing its original build material guard",
                ));
            }
            let bsp = self
                .bsp
                .as_ref()
                .ok_or_else(|| io::Error::other("Packed Water output has no BSP"))?;
            if self.report.has_errors() {
                return Err(io::Error::other(
                    "Packed Water build diagnostics contain errors",
                ));
            }
            plan.verify_source_metadata()?;
            water_assets::verify_packed_water(bsp, &plan.manifest(), control)?;
        }
        if let Some(plan) = &self.static_prop_assets {
            if self.material_sources.is_none() {
                return Err(io::Error::other(
                    "Packed static-prop output is missing its original build asset guard",
                ));
            }
            let bsp = self
                .bsp
                .as_ref()
                .ok_or_else(|| io::Error::other("Packed static-prop output has no BSP"))?;
            if self.report.has_errors() {
                return Err(io::Error::other(
                    "Packed static-prop build diagnostics contain errors",
                ));
            }
            plan.verify_source_metadata()?;
            static_prop_assets::verify_packed_static_props(bsp, &plan.manifest(), control)?;
        }
        if let Some(sources) = &self.material_sources {
            sources.verify_metadata()?;
        }
        if let Some(sources) = self.static_prop_source_guard()? {
            sources.verify_metadata()?;
        }
        let prop_lighting_sources = if let Some(plan) = &self.prop_lighting_assets {
            let bsp = self
                .bsp
                .as_ref()
                .ok_or_else(|| io::Error::other("Static-prop vertex lighting output has no BSP"))?;
            if self.report.has_errors() {
                return Err(io::Error::other(
                    "Static-prop vertex lighting diagnostics contain errors",
                ));
            }
            plan.verify_source_metadata()?;
            prop_lighting_assets::verify_generated_prop_lighting(bsp, plan.manifest(), control)?;
            Some(plan.source_guard())
        } else {
            None
        };
        if self.bsp.is_none() && self.leak.is_none() {
            return Ok(None);
        }
        control.advance(Stage::Writing).map_err(io::Error::other)?;
        let (destination, bytes, success) = if let Some(bsp) = &self.bsp {
            (&reservation.destination, bsp.to_bytes(), true)
        } else if let Some(leak) = &self.leak {
            let text: String = leak
                .points
                .iter()
                .map(|&point| format!("{}\n", source_formats::vmf::format_vec3(point)))
                .collect();
            (&reservation.pointfile, text.into_bytes(), false)
        } else {
            return Ok(None);
        };
        let destination_path = destination.physical_path().to_owned();
        let mut staged = reservation.staged;
        staged.retarget_output(destination)?;
        for chunk in bytes.chunks(64 * 1024) {
            control.checkpoint().map_err(io::Error::other)?;
            staged.file_mut().write_all(chunk)?;
        }
        staged.sync_all()?;
        Ok(Some(PreparedWrite {
            staged,
            destination: destination_path,
            success,
            instance_dependencies: self.instance_dependencies.clone(),
            instance_output_stamp,
            prop_lighting_sources,
            material_sources: self.material_sources.clone(),
            static_prop_sources: self.static_prop_sources.clone(),
        }))
    }
}

fn build(
    prepared_instances: &instances::Prepared<'_>,
    fs: &GameFs,
    output: &mut Output,
    options: Options,
    context: Option<&CompileContext>,
    resources: CompileResources<'_>,
    control: &Control,
) -> Result<(), String> {
    let vmf = prepared_instances.compilation_vmf()?;
    map_core::context::Metadata::parse(vmf)?;
    let mut face_origins = face_origins::FaceOrigins::prepare(vmf, prepared_instances);
    options.validate()?;
    let emission_file = lighting::emission::file(&vmf.world.properties)?;

    control.advance(Stage::Loading)?;
    for entity in &vmf.entities {
        control.checkpoint()?;
        if let Some(diagnostic) = map::unresolved_instance_diagnostic(entity) {
            output.report.diagnostics.push(diagnostic);
        }
        if !entity.hidden
            && entity.properties.iter().any(|(key, value)| {
                map_core::light::value_kind(entity.classname().unwrap_or_default(), key).is_some()
                    && value.contains('$')
            })
        {
            output.report.diagnostics.push(Diagnostic::error(
                "Unresolved light-value parameter requires a literal binding on the immediately containing instance",
                Some(format!("entity:{}", entity.id)),
                entity.origin().filter(|point| map::within_compile_bounds(*point)),
            ));
        }
    }
    if output.report.has_errors() {
        return Ok(());
    }
    if options.generate_reflections && context.is_none() {
        return Err("Generate reflections requires an explicit output CompileContext".into());
    }
    let radar_context = options
        .radar_overview
        .enabled()
        .then(|| context.ok_or("Radar overview requires an explicit output CompileContext"))
        .transpose()?;
    if options.generate_reflections {
        cubemap_assets::binding::capture_preflight(vmf)?;
    }
    let caster_requests = match brush_shadow_casters::requests(vmf, control) {
        Ok(requests) => requests,
        Err(diagnostic) => {
            output.report.diagnostics.push(diagnostic);
            return Ok(());
        }
    };
    let material_sources = Some(
        prepared_instances
            .material_sources
            .clone()
            .unwrap_or_else(|| {
                if emission_file.is_some()
                    || !caster_requests.is_empty()
                    || options.pack_water_assets
                    || options.pack_static_prop_assets
                    || options.brush_texture_shadows
                    || prepared_instances.has_brush_models()
                {
                    asset_sources::BuildMaterialSources::default()
                } else {
                    asset_sources::BuildMaterialSources::with_retained_material_text()
                }
            }),
    );
    decals::validate(
        vmf,
        fs,
        material_sources
            .as_ref()
            .ok_or("Decal material capture is unavailable")?,
        &mut output.report,
        control,
    )?;
    if output.report.has_errors() {
        return Ok(());
    }
    let mut emission_input = lighting::emission::preflight(
        prepared_instances,
        &caster_requests,
        fs,
        material_sources
            .as_ref()
            .ok_or("Emission material capture is unavailable")?,
        options,
        control,
        &mut output.report,
    )?;
    output.stats.material_emission = emission_input
        .as_ref()
        .map(lighting::emission::Input::stats);
    if let Some(sources) = &material_sources
        && let Err(diagnostic) = brush_shadow_casters::validate(
            &caster_requests,
            fs,
            sources,
            control,
            options.brush_texture_shadows,
        )
    {
        output.report.diagnostics.push(diagnostic);
        return Ok(());
    }
    if prepared_instances.has_brush_models()
        && let Err(diagnostic) = prepared_instances.validate_brush_model_materials(
            fs,
            material_sources
                .as_ref()
                .ok_or("Child brush models require original material sources")?,
            control,
            options.brush_texture_shadows,
        )
    {
        output.report.diagnostics.push(diagnostic);
        return Ok(());
    }
    if !caster_requests.is_empty() && !options.lighting.performs_lighting() {
        output.report.diagnostics.push(Diagnostic::info(
            format!("Brush global shadows: {} admitted Shadows Yes source request(s); not baked in Fullbright", caster_requests.len()),
            None, None,
        ));
    }
    let prepared = cordons::prepare_with_material_sources(
        vmf,
        fs,
        &mut output.report,
        control,
        material_sources.as_ref(),
    )?;
    face_origins = face_origins.and_then(|mut origins| {
        origins.add_region(&prepared)?;
        Ok(origins)
    });
    output.stats.compile_region = prepared.region;
    let vmf = prepared.vmf.as_ref();
    if output.stats.compile_region.is_some()
        && let Err(problem) = prepared_instances.check_region_parents(vmf, control)
    {
        output.report.diagnostics.push(problem);
        return Ok(());
    }
    let prop_sources = options
        .bake_static_prop_vertices
        .then_some(if options.bounces == 0 {
            materials::PropSourceMode::Direct
        } else {
            materials::PropSourceMode::WithReflectivity
        });
    let mut map = map::Map::load_with_options(
        vmf,
        fs,
        &mut output.report,
        control,
        map::LoadOptions {
            prop_sources,
            material_sources: material_sources.as_ref(),
            brush_texture_shadows: options.brush_texture_shadows,
            liquid_cuts: Some(&prepared.liquid_cuts),
        },
    )?;
    if !output.report.has_errors() {
        if let Some(sources) = &material_sources {
            vscripts::capture(vmf, &map.entities, fs, sources, &mut output.report, control)?;
        }
        if let Some(region) = &output.stats.compile_region {
            region.validate_shell(&map, control)?;
        }
        prepared
            .liquid_cuts
            .validate(&map, &mut output.report, control)?;
        water::validate_static_slime_materials(
            &mut map,
            material_sources
                .as_ref()
                .ok_or("Static slime requires original build material sources")?,
            &mut output.report,
            control,
        )?;
    }
    water_analog::admit_mode(&map, options.physics, &mut output.report);
    if output.report.has_errors() {
        return Ok(());
    }
    if options.terrain_lighting_normals == TerrainLightingNormals::NativeClient {
        let mut checked = std::collections::BTreeSet::new();
        for terrain in &map.terrains {
            control.checkpoint()?;
            if checked.insert(terrain.material) {
                map.materials
                    .native_terrain_shader(terrain.material, control)
                    .map_err(|error| {
                        format!("solid:{} side:{}: {error}", terrain.solid, terrain.side)
                    })?;
            }
        }
    }
    let water_plan = if options.pack_water_assets
        && let Some(sources) = &material_sources
        && !output.report.has_errors()
    {
        let mut surface_water = std::collections::BTreeSet::new();
        for brush in &map.brushes {
            control.checkpoint()?;
            let surfaces = brush
                .material_sides()
                .map(|side| side.material)
                .chain(brush.submerged_top.as_ref().map(|top| top.material));
            for index in surfaces {
                let info = map.materials.get(index);
                if !info.water && info.contents & bsp::contents::WATER != 0 {
                    surface_water.insert(index);
                }
            }
        }
        let roots = map
            .materials
            .iter()
            .filter(|info| info.water || info.contents & bsp::contents::SLIME != 0)
            .chain(
                surface_water
                    .into_iter()
                    .map(|index| map.materials.get(index)),
            )
            .map(|info| {
                water_dependencies::logical_material_path(&info.name.to_ascii_lowercase())
                    .map_err(|error| format!("Pack liquid assets: material {}: {error}", info.name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Some(
            (if options.generate_reflections && options.lighting == LightingMode::DirectLdrHdr {
                water_assets::collect_reflective_water_asset_plan
            } else {
                water_assets::collect_water_asset_plan
            })(
                roots.iter().map(String::as_str),
                fs,
                sources,
                &bsp::PakArchive::default(),
                bsp::PakLimits::default(),
                control,
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let reflection_plan = if options.generate_reflections && !output.report.has_errors() {
        control.advance(Stage::PrepareReflections)?;
        output.report.diagnostics.retain(|item| {
            !item.message.starts_with("Cubemap sample records compiled;")
                && !item
                    .message
                    .starts_with("Cubemap face bindings require Generate reflections;")
        });
        Some(cubemap_assets::prepare(
            vmf,
            fs,
            &mut map,
            context.unwrap(),
            cubemap_assets::binding::PrepareOptions {
                terrain_aliases: &prepared.terrain_side_aliases,
                capture_scene: true,
                hdr: options.lighting == LightingMode::DirectLdrHdr,
                sources: material_sources
                    .as_ref()
                    .ok_or("Reflection source owner is missing")?,
            },
            &mut output.report,
            control,
        )?)
    } else {
        None
    };
    output.stats.brushes = map.brushes.len();
    let brush_models = map
        .entities
        .iter()
        .skip(1)
        .filter(|e| !e.brushes.is_empty())
        .count();
    emit::check_count(
        "models including the world",
        brush_models + 1,
        bsp::MAX_PHYSICS_MODELS,
    )?;
    output.stats.cubemap_samples = map.cubemaps.len();
    output.stats.displacements = map.terrains.len();
    output.stats.hint_surfaces = map.hints.len();
    output.stats.displacement_vertices = map
        .terrains
        .iter()
        .map(|terrain| terrain.vertices.len())
        .sum();
    output.stats.displacement_triangles = map
        .terrains
        .iter()
        .map(|terrain| terrain.triangles.len())
        .sum();
    output.stats.displacement_smoothing_overrides = map
        .terrains
        .iter()
        .filter(|terrain| terrain.smoothing_angle.is_some())
        .count();
    let mut no_preview_materials = 0;
    for info in map.materials.iter() {
        if matches!(
            &info.metrics,
            materials::MetricState::Resolved(materials::TextureMetrics {
                dimension_source: materials::DimensionSource::NativeNoPreview,
                ..
            })
        ) {
            no_preview_materials += 1;
        }
        if !info.found {
            output.report.diagnostics.push(Diagnostic::warning(
                format!("material {} was not found", info.name),
                None,
                None,
            ));
        }
        output.report.diagnostics.extend(
            info.warnings
                .iter()
                .map(|message| Diagnostic::warning(message, None, None)),
        );
    }
    if no_preview_materials != 0 {
        output.report.diagnostics.push(Diagnostic::info(
            format!(
                "SDK no-preview dimensions (128x128) selected for {no_preview_materials} materials by authored convention; diffuse reflectivity resolves independently"
            ),
            None,
            None,
        ));
    }
    if output.report.has_errors() {
        return Ok(());
    }
    if options.lighting.performs_lighting() {
        output.stats.switchable_light_groups = lighting::styles::prepare(&mut map, control)?;
    }
    map.liquid = physics::liquid::Controls::prepare(&map, vmf, options.physics, control)?;
    let neighbors = map.connect_terrain(&mut output.report, control)?;
    output.stats.displacement_neighbor_pairs = neighbors.pairs;
    output.stats.displacement_corner_neighbor_pairs = neighbors.corner_pairs;
    output.stats.displacement_mixed_power_pairs = neighbors.mixed_pairs;
    output.stats.displacement_half_edge_pairs = neighbors.half_pairs;
    output.stats.displacement_lod_disabled_vertices = neighbors.disabled_vertices;
    output.stats.displacement_lod_snapped_vertices = neighbors.snapped_vertices;
    let structural: Vec<usize> = map.entities[0]
        .brushes
        .iter()
        .copied()
        .filter(|&i| map.brushes[i].structural())
        .collect();
    control.advance(Stage::WorldTree)?;
    let (mut tree, hint_priority) = tree::Tree::build_with_hints(
        &map.brushes,
        &structural,
        &mut map.planes,
        &map.hints,
        control,
        &mut output.report,
    )?;
    control.advance(Stage::Portals)?;
    let mut portals = portals::build_controlled(&tree, &map.planes, control)?;
    control.advance(Stage::Flood)?;
    let region_build = output.stats.compile_region.is_some();
    output.leak = portals::flood_controlled(
        &mut tree,
        &map.planes,
        &portals,
        map.entities
            .iter()
            .filter(|entity| !region_build || !cordons::is_global(&entity.classname)),
        &mut output.report,
        control,
    )?;
    if output.report.has_errors() {
        if let Some(sources) = &material_sources {
            output.material_sources = Some(
                sources
                    .source_guard(fs, control)
                    .map_err(|error| error.to_string())?,
            );
        }
        return Ok(());
    }
    if let Some(region) = &output.stats.compile_region {
        region.validate_flood(&tree, &map.planes, control)?;
    }
    control.advance(Stage::Hints)?;
    water_analog::admit_world(
        &map,
        &tree,
        output.stats.compile_region.as_ref(),
        &mut output.report,
        control,
    )?;
    if output.report.has_errors() {
        return Ok(());
    }
    let hints = hints::apply(&map, &mut tree, &mut output.report, control, hint_priority)?;
    output.stats.hint_splits = hints.splits;
    output.stats.hint_priority_splits = hints.priority_splits;
    output.stats.hint_work = hints.work;
    if hints.splits > 0 || !map.occluders.is_empty() {
        control.advance(Stage::Portals)?;
        portals = portals::build_controlled(&tree, &map.planes, control)?;
    }
    control.advance(Stage::Areas)?;
    let areas = areas::build(&mut map, &tree, &portals, control)?;
    map::occluders::assign_areas(
        &mut map,
        &tree,
        &portals,
        &areas,
        &mut output.report,
        control,
    )?;
    if output.report.has_errors() {
        return Ok(());
    }
    output.stats.areas = areas.data.areas.len().saturating_sub(1);
    output.stats.areaportals = map.area_portals.len();
    output.stats.areaportal_windows = map
        .area_portals
        .iter()
        .filter(|portal| map.entities[portal.entity].classname == "func_areaportalwindow")
        .count();
    output.stats.areaportal_vertices = areas.data.clip_vertices.len();
    control.advance(Stage::Water)?;
    let mut water = water::build(&map, &tree, &portals, &mut output.report, control)?;
    output.stats.water_regions = water.records.len();
    output.stats.water_leaves = water.leaves.iter().filter(|&&region| region >= 0).count();
    if output.report.has_errors() {
        return Ok(());
    }
    if options.pack_water_assets {
        for record in &water.records {
            let texinfo = &map.texinfos.infos[record.surface_texinfo as usize];
            let material = map.materials.get(map.texdata[texinfo.texdata as usize]);
            if !material.water && material.contents & bsp::contents::SLIME == 0 {
                return Err(format!(
                    "Pack liquid assets requires a Water shader or static opaque slime on a structural pool. Material {} is outside that subset",
                    material.name
                ));
            }
        }
    } else if map
        .materials
        .iter()
        .any(|info| info.contents & water::LIQUID_CONTENTS != 0)
    {
        output.report.diagnostics.push(Diagnostic::warning("Keep liquid materials mounted. Pack liquid assets embeds supported static material dependencies", None, None));
    }
    if !water.records.is_empty()
        && !map
            .entities
            .iter()
            .any(|entity| entity.classname == "water_lod_control")
    {
        map.entities.push(map::MapEntity {
            id: 0,
            classname: "water_lod_control".into(),
            properties: vec![
                ("classname".into(), "water_lod_control".into()),
                ("cheapwaterstartdistance".into(), "1000".into()),
                ("cheapwaterenddistance".into(), "2000".into()),
            ],
            brushes: Vec::new(),
            origin: None,
        });
    }
    control.advance(Stage::Visibility)?;
    let (mut visibility, visclusters) = visibility::build_authored(
        visclusters::Context {
            map: &map,
            tree: &tree,
            areas: &areas,
            water: &water,
            control,
        },
        &portals,
        &mut output.report,
        options.visibility,
    )?;
    if !water.records.is_empty() {
        water.fog_tests = visibility.water_fog_tests(&tree, &water.leaves, control)?;
    }
    output.stats.visibility_solved_clusters = visclusters.solved_clusters;
    output.stats.viscluster_helpers = visclusters.helpers;
    output.stats.viscluster_groups = visclusters.groups;
    output.stats.viscluster_grouped_leaves = visclusters.grouped_leaves;
    output.stats.clusters = visibility.count;
    output.stats.visibility_portals = visibility.portals;
    output.stats.visibility_bytes = visibility.data.len();
    output.stats.visibility_mode = options.visibility;
    output.stats.visibility_work = visibility.work;
    output.stats.visibility_removed_pairs = visibility.removed_pairs;
    output.stats.visibility_workers = visibility.workers;
    output.report.diagnostics.push(Diagnostic::info(
        match options.visibility {
            VisibilityMode::Fast => "Visibility uses conservative portal bounds; choose Detailed for portal separator clipping",
            VisibilityMode::Detailed => "Visibility uses bounded portal separator clipping and source-cluster tasks",
        },
        None,
        None,
    ));
    control.advance(Stage::Faces)?;
    let mut retained_points = 0;
    let retention = if !options.lighting.performs_lighting() {
        faces::SourceRetention::None
    } else if options.smoothing_angle == 0 {
        faces::SourceRetention::Assigned
    } else {
        faces::SourceRetention::All
    };
    let world_retention = if !options.lighting.performs_lighting() {
        faces::SourceRetention::Assigned
    } else {
        retention
    };
    let mut faces = faces::build_with_water_regions(
        &map,
        &tree,
        0,
        control,
        world_retention,
        &mut retained_points,
        &water.leaves,
    )?;
    let removed_caps = {
        let sources = material_sources
            .as_ref()
            .ok_or("Internal detail caps require captured original material sources")?;
        if !map.materials.uses_build_sources(sources) {
            return Err("Internal detail caps require the map's original material capture".into());
        }
        let material_count = map.materials.iter().count();
        let mut checked = Vec::new();
        checked
            .try_reserve_exact(material_count)
            .map_err(|error| format!("Cannot allocate internal-cap material checks: {error}"))?;
        checked.resize(material_count, false);
        let mut opaque = |index| {
            control.checkpoint()?;
            let info = map.materials.get(index);
            if !instances::brush_models::ordinary(info)
                || !info.draws
                || info.surface & source_formats::bsp::surf::NODRAW != 0
            {
                return Ok(false);
            }
            if !checked[index] {
                brush_shadow_casters::validate_material(&info.name, sources, control, false)?;
                checked[index] = true;
            }
            Ok(true)
        };
        faces::remove_internal_caps(&map, &mut faces, &mut opaque, control)?
    };
    if removed_caps > 0 {
        output.report.diagnostics.push(Diagnostic::info(
            format!("Removed {removed_caps} fully covered internal opaque detail caps"),
            None,
            None,
        ));
    }
    faces.extend(map.terrain_faces(&tree, &mut output.report, control)?);
    if output.report.has_errors() {
        return Ok(());
    }
    let mut models = vec![emit::Model {
        entity: 0,
        tree,
        faces,
    }];
    control.advance(Stage::Models)?;
    for entity in 1..map.entities.len() {
        control.checkpoint()?;
        let indices = &map.entities[entity].brushes;
        if indices.is_empty() {
            continue;
        }
        let tree = tree::Tree::build_controlled(&map.brushes, indices, &mut map.planes, control)?;
        let faces = faces::build_with_smoothing(
            &map,
            &tree,
            entity,
            control,
            retention,
            &mut retained_points,
        )?;
        models.push(emit::Model {
            entity,
            tree,
            faces,
        });
    }
    water_analog::admit_models(&map, &models, &mut output.report);
    if output.report.has_errors() {
        return Ok(());
    }
    control.advance(Stage::SkyVisibility)?;
    visibility.mark_sky(&map, &models[0].faces, control)?;
    output.stats.sky_clusters = visibility.sky.iter().filter(|&&flags| flags != 0).count();
    let revision = vmf
        .version_info
        .as_ref()
        .and_then(|p| p.get("mapversion"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    control.advance(Stage::Emitting)?;
    let emission = emit::build(
        &map,
        &models,
        &visibility,
        &water,
        &areas,
        revision,
        control,
        face_origins,
        &mut output.report,
    )?;
    sky_areas::validate(&map, &emission.bsp, &mut output.report, control)?;
    if output.report.has_errors() {
        return Ok(());
    }
    let visibility_inspection = visibility_inspection::Pending::capture(
        portals,
        &emission.world_leaf_nodes,
        &models[0].tree,
        &visibility.clusters,
        control,
    );
    control.checkpoint()?;
    let mut bsp = emission.bsp;
    if let Some(assets) = &vmf.assets {
        let archive = bsp::PakArchive {
            entries: assets.entries().to_vec(),
        };
        bsp.set_pak_data_controlled(&archive, bsp::PakLimits::default(), &mut || {
            control.checkpoint().map_err(io::Error::other)
        })
        .map_err(|error| format!("Portable map assets: {error}"))?;
    }
    if let Some(data) = bsp.occlusion().map_err(|error| error.to_string())? {
        output.stats.occluders = data.occluders.len();
        output.stats.occluder_polygons = data.polygons.len();
        output.stats.occluder_vertex_refs = data.vertex_indices.len();
    }
    if let Some(data) = bsp.overlay_data().map_err(|error| error.to_string())? {
        output.stats.overlays = data.overlays.len();
        output.stats.overlay_face_refs = data
            .overlays
            .iter()
            .map(|overlay| overlay.face_count())
            .sum();
    }
    if let Some(data) = bsp
        .water_overlay_data()
        .map_err(|error| error.to_string())?
    {
        output.stats.overlays += data.overlays.len();
        output.stats.overlay_face_refs += data
            .overlays
            .iter()
            .map(|overlay| overlay.face_count())
            .sum::<usize>();
    }
    control.advance(Stage::StaticProps)?;
    let prop_stats = static_props::bake(
        vmf,
        fs,
        &mut bsp,
        &mut output.report,
        control,
        map.materials.prop_lighting_sources_mut(),
        &prepared_instances.static_prop_metadata(),
        material_sources
            .as_ref()
            .filter(|_| options.pack_static_prop_assets),
        options.bake_static_prop_vertices,
    )?;
    let mut prop_sources = prop_stats.sources;
    output.static_prop_sources = prop_stats.source_guard;
    if output.report.has_errors() {
        return Ok(());
    }
    output.stats.static_props = prop_stats.props;
    output.stats.static_prop_models = prop_stats.models;
    output.stats.static_prop_leaf_refs = prop_stats.leaf_refs;
    let mut static_prop_plan = if options.pack_static_prop_assets {
        let sources = material_sources
            .as_ref()
            .ok_or("Static-prop packing source owner is missing")?;
        let archive = bsp
            .pak_data_controlled(bsp::PakLimits::default(), &mut || {
                control.checkpoint().map_err(io::Error::other)
            })
            .map_err(|error| error.to_string())?;
        Some(
            static_prop_assets::collect_static_prop_asset_plan(
                &bsp,
                fs,
                sources,
                &archive,
                bsp::PakLimits::default(),
                control,
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let detail_stats = detail_props::bake(
        vmf,
        fs,
        material_sources
            .as_ref()
            .ok_or("Detail generation source owner is missing")?,
        &map,
        &models,
        &prepared.terrain_side_aliases,
        &mut bsp,
        &mut output.report,
        control,
    )?;
    if output.report.has_errors() {
        return Ok(());
    }
    let reflection_plan = if let Some(mut plan) = reflection_plan {
        plan.record_details(vmf, &bsp)?;
        Some(plan.into_assets())
    } else {
        None
    };
    output.stats.detail_props = detail_stats.props;
    output.stats.detail_prop_models = detail_stats.models;
    output.stats.detail_prop_sprites = detail_stats.sprites;
    let sky_plan = if options.pack_sky_assets {
        control.advance(Stage::SkyAssets)?;
        let archive = bsp
            .pak_data_controlled(bsp::PakLimits::default(), &mut || {
                control.checkpoint().map_err(io::Error::other)
            })
            .map_err(|error| error.to_string())?;
        Some(
            sky_assets::collect_sky_asset_plan(
                vmf,
                fs,
                &archive,
                bsp::PakLimits::default(),
                control,
            )
            .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    for step in output.stats.postprocess.plan.steps {
        if !step.enabled {
            continue;
        }
        control.advance(step.stage.progress())?;
        output.stats.postprocess.begin(step.stage);
        let result: Result<(), String> = (|| {
            match step.stage {
                PostprocessStage::Lighting => {
                    let mut prop_material_sources = map.materials.take_prop_lighting_sources();
                    if let Some(reads) = &mut prop_material_sources
                        && let Some(sources) = &prop_stats.source_owner
                    {
                        reads.share_sources(sources.clone());
                    }
                    let result = lighting::bake(
                        &map,
                        &models[0].tree,
                        &visibility,
                        &mut bsp,
                        &mut output.report,
                        lighting::Settings {
                            control,
                            emission: emission_input.take(),
                            instances: prepared_instances,
                            fs,
                            vmf,
                            options,
                            smoothing_sources: &emission.smoothing_sources,
                            face_sources: &emission.face_sources,
                            model_entities: &emission.model_entities,
                            world_leaf_nodes: &emission.world_leaf_nodes,
                            detail_model_centers: &detail_stats.model_centers,
                            detail_lighting_origins: &detail_stats.lighting_origins,
                            detail_lighting_tints: &detail_stats.lighting_tints,
                            prop_sources: &prop_sources,
                            packed_props: static_prop_plan.as_mut(),
                            prop_material_sources,
                            prop_asset_sources: prop_stats.source_owner.as_ref(),
                            brush_material_sources: material_sources.as_ref().filter(|_| {
                                options.brush_texture_shadows
                                    || options.styled_model_bounces
                                    || emission_file.is_some()
                            }),
                        },
                        &mut output.stats.lighting_progress,
                    );
                    if let Some(progress) = &output.stats.lighting_progress {
                        output.stats.lighting_work =
                            (progress.preparation_work + progress.ldr_work) as usize;
                        output.stats.lighting_total_work = progress.work as usize;
                        output.stats.lightmap_samples =
                            progress.ldr_lightmap_samples_completed as usize;
                        if options.lighting == LightingMode::DirectLdrHdr {
                            output.stats.hdr = Some(HdrLightingStats {
                                lighting_work: progress.hdr_work as usize,
                                lightmap_samples: progress.hdr_lightmap_samples_completed as usize,
                                ..Default::default()
                            });
                        }
                    }
                    let stats = result?;
                    if output.report.has_errors() {
                        return Ok(());
                    }
                    if let Some(emission) = &stats.material_emission {
                        let message = if emission.source_faces == 0 {
                            "Material emission: no rendered source faces; no emission was baked"
                                .into()
                        } else {
                            format!(
                                "Material emission: {} source faces, {:.3} square units, {} LDR and {} HDR shadow rays",
                                emission.source_faces,
                                emission.source_area,
                                emission.channel_rays[0],
                                emission.channel_rays[1],
                            )
                        };
                        output
                            .report
                            .diagnostics
                            .push(Diagnostic::info(message, None, None));
                    }
                    output.world_light_origins =
                        Some(std::sync::Arc::new(stats.world_light_origins));
                    output.stats.material_emission = stats.material_emission;
                    output.stats.world_lights = stats.lights;
                    output.stats.light_styles = stats.light_styles;
                    output.stats.styled_faces = stats.styled_faces;
                    output.stats.light_style_maps = stats.light_style_maps;
                    output.stats.lighting_faces = stats.faces;
                    output.stats.lit_brush_models = stats.models;
                    output.stats.brush_shadow_models = stats.brush_shadow_models;
                    output.stats.model_lighting_faces = stats.model_faces;
                    output.stats.lightmap_samples = stats.samples;
                    output.stats.lighting_bytes = stats.bytes;
                    output.stats.lighting_work = stats.work;
                    output.stats.lighting_total_work = stats.total_work;
                    output.prop_lighting_assets = stats.prop_lighting_assets;
                    output.stats.prop_vertex_lighting = stats.prop_vertex_lighting;
                    output.stats.hdr = stats.hdr;
                    if let Some(hdr) = output
                        .stats
                        .hdr
                        .as_ref()
                        .filter(|hdr| !hdr.map_data_present)
                    {
                        let mut missing = Vec::new();
                        if hdr.lighting_bytes == 0 {
                            missing.push("HDR light samples (lump 53)");
                        }
                        if hdr.world_lights == 0 {
                            missing.push("HDR world lights (lump 54)");
                        }
                        if hdr.ambient_samples == 0 {
                            missing.push("HDR model ambient samples (lump 55)");
                        }
                        output.report.diagnostics.push(Diagnostic::warning(
                format!(
                    "HDR unavailable: incomplete map data; missing {}. These arrays must all be nonempty to activate native HDR",
                    missing.join(", ")
                ),
                None,
                None,
            ));
                    }
                    output.stats.prop_shadow_props = stats.prop_shadows.props;
                    output.stats.prop_shadow_models = stats.prop_shadows.models;
                    output.stats.prop_shadow_triangles = stats.prop_shadows.triangles;
                    output.stats.prop_shadow_disabled = stats.prop_shadows.disabled;
                    output.stats.prop_shadow_work = stats.prop_shadows.work;
                    output.stats.prop_shadow_alpha_triangles = stats.prop_shadows.alpha_triangles;
                    output.stats.prop_shadow_alpha_materials = stats.prop_shadows.alpha_materials;
                    output.stats.prop_shadow_alpha_textures = stats.prop_shadows.alpha_textures;
                    output.stats.prop_shadow_alpha_bytes = stats.prop_shadows.alpha_bytes;
                    output.stats.light_evaluations = stats.culling.evaluated;
                    output.stats.light_pvs_skipped = stats.culling.pvs_skipped;
                    output.stats.light_range_skipped = stats.culling.range_skipped;
                    output.stats.light_culling_work = stats.culling.work;
                    output.stats.ambient_samples = stats.ambient_samples;
                    output.stats.ambient_bytes = stats.ambient_bytes;
                    output.stats.bounces = stats.bounces;
                    output.stats.bounce_rays = stats.bounce_rays;
                    output.stats.bounce_samples = stats.bounce_samples;
                    output.stats.bounce_work = stats.bounce_work;
                    output.stats.model_bounce_faces = stats.model_bounce_faces;
                    output.stats.model_bounce_samples = stats.model_bounce_samples;
                    output.stats.bump_faces = stats.bump_faces;
                    output.stats.bump_lightmaps = stats.bump_lightmaps;
                    output.stats.smoothed_faces = stats.smoothed_faces;
                    output.stats.smoothed_corners = stats.smoothed_corners;
                    output.stats.normal_work = stats.normal_work;
                    output.stats.terrain_normal_inputs = stats.terrain_normal_inputs;
                    output.stats.smoothing_angle = options.smoothing_angle;
                }
                PostprocessStage::Physics => {
                    let stats = physics::bake(
                        &map,
                        &models,
                        &water,
                        physics::Settings {
                            vmf,
                            fs,
                            engine_root: resources.physics_engine_root,
                            sources: material_sources
                                .as_ref()
                                .ok_or("Engine physics source owner is missing")?,
                        },
                        &mut bsp,
                        &mut output.report,
                        control,
                    )?;
                    output.stats.physics_models = stats.models;
                    output.stats.physics_solids = stats.solids;
                    output.stats.physics_convexes = stats.convexes;
                    output.stats.physics_bytes = stats.bytes;
                    output.stats.physics_fluids = stats.fluids;
                    output.stats.physics_mesh_triangles = stats.mesh_triangles;
                    output.stats.physics_surface_properties = stats.surface_properties;
                }
            }
            Ok(())
        })();
        output.stats.postprocess.finish(
            control.cancelled(),
            result.is_err() || output.report.has_errors(),
        );
        result?;
        if output.report.has_errors() {
            return Ok(());
        }
    }
    control.checkpoint()?;
    if let Some((mut manifest, entries)) = reflection_plan {
        cubemap_assets::pack(&mut bsp, &mut manifest, entries, control)
            .map_err(|error| error.to_string())?;
        if options.reflection_bounces > 1
            && !manifest
                .face_bindings
                .iter()
                .any(|face| face.lump == bsp::lump::FACES)
        {
            return Err("More than one reflection bounce requires a rendered face bound to a cubemap. Use an env_cubemap material or set Reflection bounces to 1".into());
        }
        output.cubemap_assets = Some(manifest);
    }
    if let Some(plan) = sky_plan {
        plan.verify_sources(fs, control)
            .map_err(|error| error.to_string())?;
        plan.attach(&mut bsp, control)
            .map_err(|error| error.to_string())?;
        output.stats.sky_assets = Some(PackedSkyStats {
            family: plan.family().into(),
            channels: if plan.has_hdr() { "ldr_hdr" } else { "ldr" },
            files: plan.entries().len(),
            asset_bytes: plan.asset_bytes(),
        });
        output.sky_assets = Some(plan);
    }
    if let Some(plan) = water_plan {
        plan.verify_sources(fs, control)
            .map_err(|error| error.to_string())?;
        plan.attach(&mut bsp, control)
            .map_err(|error| error.to_string())?;
        output.stats.water_assets = Some(PackedWaterStats {
            roots: plan.roots().len(),
            channels: "ldr_hdr",
            files: plan.entries().len(),
            asset_bytes: plan.asset_bytes(),
        });
        output.water_assets = Some(plan);
    }
    if let Some(plan) = static_prop_plan {
        for ordinal in plan.lightmap_sources() {
            let source = *prop_sources
                .get(ordinal)
                .ok_or("Missing paired prop source entity")?;
            prop_sources.push(source);
        }
        output.stats.static_props = plan.uses().len();
        output.stats.static_prop_models = plan.models().len();
        plan.verify_sources(fs, control)
            .map_err(|error| error.to_string())?;
        if plan.lightmap_sources().next().is_none() {
            plan.attach(&mut bsp, control)
                .map_err(|error| error.to_string())?;
        }
        output.stats.static_prop_assets = Some(PackedStaticPropStats {
            models: plan.models().len(),
            files: plan.entries().len(),
            asset_bytes: plan.asset_bytes(),
        });
        output.static_prop_assets = Some(plan);
    }
    if let Some(context) = radar_context {
        control.advance(Stage::RadarOverview)?;
        let stats = radar::pack(&mut bsp, options.radar_overview, context, control)
            .map_err(|error| format!("Radar overview: {error}"))?;
        output.report.diagnostics.push(Diagnostic::info(
            format!(
                "Packed {} × {} radar overview at Z {}",
                stats.size, stats.size, stats.ceiling_z
            ),
            None,
            None,
        ));
        output.stats.radar_overview = Some(stats);
    }
    if let Some(sources) = &material_sources {
        output.material_sources = Some(
            sources
                .source_guard(fs, control)
                .map_err(|error| error.to_string())?,
        );
    }
    if let Some(sources) = &prop_stats.source_owner {
        output.static_prop_sources = Some(
            sources
                .source_guard(fs, control)
                .map_err(|error| error.to_string())?,
        );
    }
    output.stats.nodes = bsp.records::<bsp::Node>().map_err(|e| e.to_string())?.len();
    output.stats.leaves = bsp.records::<bsp::Leaf>().map_err(|e| e.to_string())?.len();
    output.stats.faces = bsp.records::<bsp::Face>().map_err(|e| e.to_string())?.len();
    output.stats.models = models.len();
    output.static_prop_origins =
        static_prop_origins::StaticPropOrigins::prepare(&prop_sources, prepared_instances, control)
            .and_then(|origins| origins.finish(&bsp, control))
            .map(std::sync::Arc::new);
    output.face_origins = emission
        .face_origins
        .and_then(|origins| origins.finish(&bsp))
        .map(std::sync::Arc::new);
    output.visibility_inspection = visibility_inspection
        .and_then(|pending| pending.finish(&bsp, control))
        .map(std::sync::Arc::new);
    control.checkpoint()?;
    output.bsp = Some(bsp);
    Ok(())
}

pub fn compile(vmf: &Vmf, fs: &GameFs) -> Output {
    compile_controlled(vmf, fs, &Control::default())
}

pub fn compile_controlled(vmf: &Vmf, fs: &GameFs, control: &Control) -> Output {
    compile_with_options_controlled(vmf, fs, Options::default(), control)
}

pub fn compile_with_options(vmf: &Vmf, fs: &GameFs, options: Options) -> Output {
    compile_with_options_controlled(vmf, fs, options, &Control::default())
}

pub fn compile_with_options_controlled(
    vmf: &Vmf,
    fs: &GameFs,
    options: Options,
    control: &Control,
) -> Output {
    compile_with_context_controlled(vmf, fs, options, None, control)
}

pub fn compile_with_context_controlled(
    vmf: &Vmf,
    fs: &GameFs,
    options: Options,
    context: Option<&CompileContext>,
    control: &Control,
) -> Output {
    compile_with_source_controlled(vmf, fs, options, context, None, control)
}

pub fn compile_with_source_controlled(
    vmf: &Vmf,
    fs: &GameFs,
    options: Options,
    context: Option<&CompileContext>,
    source: Option<&instances::SourceContext>,
    control: &Control,
) -> Output {
    compile_with_resources_controlled(
        vmf,
        fs,
        options,
        context,
        source,
        CompileResources::default(),
        control,
    )
}

fn mark_entity_positions(map: &Vmf, diagnostics: &mut [Diagnostic]) {
    let origins = map
        .entities
        .iter()
        .filter_map(|entity| Some((format!("entity:{}", entity.id), entity.origin()?)))
        .collect::<std::collections::HashMap<_, _>>();
    for diagnostic in diagnostics {
        let origin = diagnostic
            .object
            .as_ref()
            .and_then(|object| origins.get(object));
        if origin.is_some() && origin == diagnostic.position.as_ref() {
            diagnostic.position_space = DiagnosticPositionSpace::World;
        }
    }
}

pub fn compile_with_resources_controlled(
    vmf: &Vmf,
    fs: &GameFs,
    options: Options,
    context: Option<&CompileContext>,
    source: Option<&instances::SourceContext>,
    resources: CompileResources<'_>,
    control: &Control,
) -> Output {
    let start = Instant::now();
    let mut output = Output {
        visibility_inspection: Err("No successful compiler visibility mapping was retained".into()),
        world_light_origins: None,
        static_prop_origins: Err("No successful native prop source mapping was retained".into()),
        face_origins: Err("No successful face emission mapping was retained".into()),
        instance_dependencies: None,
        bsp: None,
        report: Report::default(),
        leak: None,
        stats: Stats::default(),
        cubemap_assets: None,
        reflection_bounces: options.reflection_bounces,
        sky_assets: None,
        water_assets: None,
        static_prop_assets: None,
        material_sources: None,
        static_prop_sources: None,
        prop_lighting_assets: None,
    };
    output.stats.lighting_mode = options.lighting;
    output.stats.terrain_lighting_normals = options.terrain_lighting_normals;
    output.stats.physics_mode = options.physics;
    output.stats.postprocess = PostprocessReport::new(options);
    output.stats.visibility_mode = options.visibility;
    let prepared = if let Err(message) = options
        .validate()
        .and_then(|_| control.advance(Stage::Loading))
    {
        Err(Diagnostic::error(message, None, None))
    } else if vmf
        .assets
        .as_ref()
        .is_some_and(|assets| fs.map_assets_digest() != Some(assets.digest()))
    {
        Err(Diagnostic::error(
            "Mount the VMF's portable assets before compiling",
            None,
            None,
        ))
    } else {
        let bindings = if instances::requires_source(vmf) && options.generate_reflections {
            cubemap_assets::binding::validate_instance_root_bindings(vmf, control)
        } else {
            Ok(())
        };
        bindings
            .map_err(|message| Diagnostic::error(message, None, None))
            .and_then(|()| {
                instances::prepare_for_compile(
                    vmf,
                    source,
                    resources.definitions,
                    fs,
                    options.brush_texture_shadows,
                    control,
                    &mut output.report,
                )
            })
    };
    match prepared {
        Err(diagnostic) => output.report.diagnostics.push(diagnostic),
        Ok(prepared) => {
            output.instance_dependencies = prepared.dependencies.clone();
            output.stats.instances = prepared.stats.clone();
            let diagnostics_before_build = output.report.diagnostics.len();
            if let Err(message) = build(
                &prepared,
                fs,
                &mut output,
                options,
                context,
                resources,
                control,
            ) && !output.report.diagnostics[diagnostics_before_build..]
                .iter()
                .any(|diagnostic| diagnostic.level == Level::Error && diagnostic.message == message)
            {
                output
                    .report
                    .diagnostics
                    .push(Diagnostic::error(message, None, None));
            }
            if let Ok(map) = prepared.compilation_vmf() {
                mark_entity_positions(
                    map,
                    &mut output.report.diagnostics[diagnostics_before_build..],
                );
            }
            if let Some(progress) = &mut output.stats.lighting_progress {
                for contributor in &mut progress.contributors {
                    if let Some((owner, file, original_entity_id)) =
                        prepared.entity_origin(contributor.compiled_entity_id)
                    {
                        contributor.entity_id = owner;
                        contributor.instance = Some(lighting::LightingInstanceSource {
                            file: map_core::entity_helpers::bounded_preview(
                                file,
                                instances::MAX_FIELD_BYTES,
                            ),
                            original_entity_id,
                            file_truncated: file.len() > instances::MAX_FIELD_BYTES,
                        });
                    }
                }
            }
            prepared.annotate(&mut output.report);
            if let Some(leak) = &mut output.leak
                && let Some(owner) = prepared.root_entity(leak.entity)
            {
                leak.entity = owner;
            }
        }
    }
    if control.cancelled() {
        output.bsp = None;
        output.leak = None;
    }
    output.stats.elapsed = start.elapsed();
    output
}

pub use physics::surface_data::definition_paths as surface_property_definition_paths;
