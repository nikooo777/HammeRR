//! Editor state shared by the UI and the MCP server. Every user-visible
//! operation goes through here, so both front ends behave identically.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use glam::{DVec2, DVec3};
use map_core::document::ChangeKind;
use map_core::query::{self, Hit, Ray};
use map_core::surface::{self, FaceId, SurfaceEdit};
use map_core::{Document, EditError, ObjectId, Transaction};
use render::{Camera, MaterialLibrary, Projection, SceneMesh, ViewOptions};
use source_formats::fgd::{self, Catalog, ClassKind};
use source_formats::gamefs::GameFs;
use source_formats::keyvalues::WriteOptions;
use source_formats::vmf::{Vmf, parse_vec3};

use crate::game;
use crate::inspector;
use crate::spatial;
use link_check::{DIFFERS_FROM_PREVIEW, LinkCheck, NewNames, Previewed};
use save_all::MapFile;

pub mod arrangement;
#[cfg(feature = "mcp")]
pub mod assistant;
pub mod atlas_texturing;
mod baked_build;
pub mod baked_lightmaps;
pub mod baked_prop_vertices;
pub mod baked_surfaces;
pub mod brush_batch;
mod buffer_replacement;
pub mod bulk_entities;
pub mod compiled_details;
mod compiled_source_selection;
pub mod compiled_visibility;
pub mod compiled_world_lights;
mod document_close;
mod inspection_framing;
mod link_check;
pub mod outside_changes;
mod similar_names;

mod save_all;
mod workspace_snapshot;
pub use buffer_replacement::BufferReplacementReview;
pub use document_close::{
    COMPONENT_DRAG, COMPONENT_PICKING, DocumentCloseReview, LINKED_PATH, PASTE, POLYGON, PRIMITIVE,
    REPEAT, SCATTER, TERRAIN_HANDLES,
};
pub(crate) use workspace_snapshot::WorkspaceSourceGuard;
pub mod carving;
pub mod checks;
pub mod clip_drag;
pub mod clip_points;
pub mod clipboard;
pub mod clipping;
pub mod color_correction;
mod color_palette;
mod colors;
pub mod compilation;
pub mod compile_region;
pub mod component_drag;
pub mod component_picking;
pub mod components;
pub mod content_profiles;
pub mod content_refresh;
pub mod context;
pub mod cubemap_bindings;
pub mod definitions;
mod detail_dictionary;
pub mod entity_gallery;
pub mod entity_graph;
pub mod entity_placement;
pub mod extent;
pub mod external_comparison;
mod favorites;
pub mod fgd_helpers;
mod polygon_outline;
pub use polygon_outline::{DrawingPlane, OverlaySpot};
pub mod portable_maps;

pub mod fog;
pub mod grid_preferences;
pub mod groups;
pub mod history;
pub mod hollowing;
pub mod instance_collapse;
pub mod instance_contents;
pub mod instance_extraction;
pub mod instance_reference;
pub mod layers;
mod lighting_preview;
pub mod linked_path;
mod management;
pub mod material_assets;
mod material_catalog;
pub mod material_preview;
pub mod material_search;
pub mod material_source;
pub mod measurements;
pub mod merging;
pub mod model_animation;
mod model_attachments;
pub mod model_browser;
mod model_motion;
pub mod model_parenting;
pub mod models;
mod native_capture;
pub(crate) mod native_view;
pub mod navigation_preferences;
pub mod object_picking;
pub mod overlay;
pub mod paint;
pub mod particles;
pub mod pivot_preferences;
pub mod placement;
pub mod pointfiles;
pub mod prefabs;
pub mod presentation;
pub mod preview_preferences;
pub mod primitives;
pub mod recent;
mod scene_display;
pub use scene_display::SceneDisplayRenderGuard;
pub mod selection_filters;
pub mod selection_preferences;
pub mod shortcuts;
mod view;
mod viewport_pick;
mod worker;
pub use view::ViewUpdate;
pub mod editor_visibility;
mod installed_skies;
mod recovery;
pub mod repeat;
pub mod rope_placement;
pub mod ropes;
mod saved_defaults;
pub mod saved_views;
mod shown_previews;
pub mod sky3d_preview;
mod sky_preview;
pub mod sounds;
mod starter_room;
pub mod statistics;
pub mod surface_vertex;
mod surfaces;
pub mod terrain_handles;
pub mod terrain_removal;
pub mod terrain_strokes;
pub mod terrain_triangles;
pub mod terrain_vertices;
pub mod transform_pivot;
mod uv_variation;
pub mod view_layout;
pub mod visibility_categories;
pub mod visibility_profiles;
pub mod volume;
pub mod working_region;
pub mod workplane;
pub mod workspace_preferences;
pub use clipping::{ClipPreview, ClipRequest};

pub use management::{
    ManagedProperty, ObjectFilter, ObjectReport, PropertyChange, PropertyDraft, PropertyTarget,
};
pub(crate) use recovery::RecoveryCompletion;
pub use recovery::RecoveryRequest;
pub use surfaces::GroupProjection;
mod connections;
pub use connections::{
    ConnectionBatchAction, ConnectionBatchDraft, ConnectionDraft, ConnectionFields,
    ConnectionPatch, ConnectionRecord, ConnectionRowTarget,
};
pub mod reference_images;
mod references;
pub use references::RenameDraft;
mod manipulation;

mod previews;
mod rename_view;

pub use manipulation::{
    AreaPreview, GridSnap, GridSnapMode, GridSnapPreview, ObjectGridSnap, Pointer, TransformDrag,
    TransformPreview, TransformTool, is_box,
};

const LOG_LENGTH: usize = 50;

struct FacePreview {
    token: u64,
    document: Document,
    edits: Vec<(FaceId, SurfaceEdit)>,
    terrain_mask_token: Option<u64>,
    atlas: Option<atlas_texturing::PreviewGuard>,
    terrain_context: Option<Arc<clipping::context::Context>>,
    render_error: Option<String>,
}

pub use material_preview::{
    Channel as MaterialPreviewChannel, Layer as MaterialPreviewLayer, MaterialPreview,
};

#[derive(Clone)]
struct Snapshot {
    generation: u64,
    revision: u64,
}

struct LeakRoute {
    job: u64,
    snapshot: Snapshot,
    instance_definitions: Option<u64>,
    leak: compiler::Leak,
}

struct CompiledMap {
    visibility_inspection: Result<Arc<compiler::visibility_inspection::Snapshot>, String>,
    world_light_origins: Option<Arc<compiler::world_light_origins::WorldLightOrigins>>,
    static_prop_origins: Result<Arc<compiler::static_prop_origins::StaticPropOrigins>, String>,
    claim: Option<crate::path_claims::Claim>,
    output_identity: Result<compiler::FileIdentity, String>,
    face_origins: Result<std::sync::Arc<compiler::face_origins::FaceOrigins>, String>,
    path: PathBuf,
    snapshot: Snapshot,
    options: compiler::Options,
    content_epoch: u64,
    lightmap_identity: baked_lightmaps::BuildIdentity,
    prop_lighting_guard: Option<compiler::asset_sources::AssetSourceGuard>,
    material_sources: Option<MaterialSources>,
    static_prop_sources: Option<StaticPropSources>,
    instance_dependencies: Option<compiler::instances::DependencyGuard>,
    instance_source_path: Option<PathBuf>,
    instance_definitions: Option<u64>,
}

#[derive(Clone)]
struct MaterialSources {
    guard: compiler::asset_sources::AssetSourceGuard,
    game: Arc<GameFs>,
}

impl MaterialSources {
    fn verify(&self, control: &compiler::Control) -> Result<(), String> {
        self.guard
            .verify_resolved_sources(&self.game, control)
            .map_err(|error| format!("Consumed compiler material source changed: {error}"))
    }
}

#[derive(Clone)]
struct StaticPropSources {
    guard: compiler::asset_sources::AssetSourceGuard,
    game: Arc<GameFs>,
    content_epoch: u64,
}

impl StaticPropSources {
    fn verify(&self, control: &compiler::Control) -> Result<(), String> {
        self.guard.verify_resolved_sources(&self.game, control).map_err(|error| {
            format!("Static-prop model/physics sources changed since compilation; compile again: {error}")
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    User,
    Agent,
    System,
}

#[derive(Clone)]
pub(crate) struct SessionContent {
    pub game: Arc<GameFs>,
    pub error: Option<String>,
}

impl SessionContent {
    pub fn new(game: Result<GameFs, String>) -> Self {
        let (game, error) = match game {
            Ok(game) => (game, None),
            Err(error) => (GameFs::default(), Some(error)),
        };
        Self {
            game: Arc::new(game),
            error,
        }
    }
}

impl Actor {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "you",
            Self::Agent => "agent",
            Self::System => "system",
        }
    }
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub actor: Actor,
    pub text: String,
    pub at: Instant,
    /// The MCP tool whose call produced an agent entry.
    pub tool: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectMode {
    Replace,
    Add,
    Remove,
    Toggle,
}

/// Counts what only looks different. Nothing that is being edited depends on it.
#[derive(Default)]
struct Drawing {
    scene: u64,
    view: u64,
}

impl Drawing {
    fn refresh(&mut self) {
        self.scene += 1;
        self.view += 1;
    }
}

pub struct Session {
    #[cfg(feature = "mcp")]
    pub(crate) ai_route: Option<crate::mcp::plans::Route>,
    #[cfg(feature = "mcp")]
    assistant: assistant::State,
    content_profiles: content_profiles::State,
    content_refresh: content_refresh::State,
    reference_images: reference_images::State,
    color_correction: color_correction::State,
    file_claims: crate::path_claims::Binding,
    instance_contents: instance_contents::State,
    rope_preview: ropes::State,
    entity_graph: entity_graph::State,
    compile_region: compile_region::State,
    overlay: overlay::State,
    cubemap_bindings: cubemap_bindings::State,
    geometry: previews::State,
    groups: groups::State,
    layers: layers::State,
    prefabs: prefabs::State,
    model_browser: model_browser::State,
    instance_reference: instance_reference::State,
    instance_extraction: instance_extraction::State,
    external_comparison: external_comparison::State,
    sounds: sounds::State,
    particles: particles::State,
    placement: placement::State,
    model_animation: model_animation::State,
    model_attachments: model_attachments::State,
    models: std::cell::RefCell<render::models::Library>,
    game: Arc<GameFs>,
    portable_sources: portable_maps::Sources,
    game_error: Option<String>,
    document: Document,
    history_actors: BTreeMap<u64, Actor>,
    history_selections: BTreeMap<u64, BTreeSet<ObjectId>>,
    history_save_serial: u64,
    path: Option<PathBuf>,
    selection: BTreeSet<ObjectId>,
    selection_filters: selection_filters::State,
    selection_preferences: selection_preferences::State,
    face_selection: BTreeSet<FaceId>,
    connected_face_seed: Option<FaceId>,
    single_brushes: BTreeSet<u32>,
    face_mode: bool,
    face_preview_serial: u64,
    terrain_triangle_highlight: Option<terrain_triangles::Highlight>,
    terrain_point_faces: Vec<FaceId>,
    terrain_triangle_serial: u64,
    terrain_strokes: terrain_strokes::State,
    terrain_handles: terrain_handles::State,
    surface_sample: Option<surface::SurfaceSample>,
    recovery: recovery::State,
    recent_maps: recent::Binding,
    recent_operation: recent::State,
    checks: checks::State,
    material_search: material_search::State,
    context: context::State,
    measurements: measurements::State,
    clip_tool: bool,
    clip_terrain_mode: map_core::clip::TerrainMode,
    clip_blend_mode: map_core::clip::TerrainBlendMode,
    clip_partition_neighbors: bool,
    clip_epoch: u64,
    clip_points: Option<clip_points::Draft>,
    polygon_outline: Vec<DVec3>,
    polygon_outline_closed: bool,
    view_before_clip: Option<clipping::ViewBeforeClip>,
    clip_handles: clip_drag::Options,
    clip_drag: Option<clip_drag::Drag>,
    transform_tool: TransformTool,
    transform_pivot: transform_pivot::State,
    surface_vertices: surface_vertex::State,
    transform_drag: Option<TransformDrag>,
    area_preview: Option<AreaPreview>,
    area_serial: u64,
    pointfile: pointfiles::State,
    volume: volume::State,
    connection_draft: Option<ConnectionDraft>,
    connection_serial: u64,
    rename_draft: Option<RenameDraft>,
    rename_serial: u64,
    property_draft: Option<PropertyDraft>,
    typed_value: Option<String>,
    typed_value_serial: u64,
    bulk_entities: bulk_entities::State,
    management_serial: u64,
    visibility_restore: Option<management::VisibilityRestore>,
    working_region: working_region::State,
    area_rule: map_core::region::Match,
    area_mode: SelectMode,
    interaction_epoch: u64,
    material_index: Option<Vec<String>>,
    material_shaders: material_catalog::ShaderIndex,
    material_reload: Option<material_assets::Report>,
    material_favorites: favorites::Binding,
    color_palette: color_palette::Binding,
    map_palette_scope: String,
    material_recent: VecDeque<String>,
    camera: Camera,
    view_layout: view_layout::State,
    view: ViewOptions,
    flat_surface: render::SurfaceView,
    material_clock: Option<(Instant, f32)>,
    fog_preview: fog::State,
    sky3d_preview: sky3d_preview::State,
    spatial: spatial::Settings,
    workplane: workplane::State,
    grid_preferences: grid_preferences::State,
    pivot_preferences: pivot_preferences::State,
    preview_preferences: preview_preferences::State,
    workspace_preferences: workspace_preferences::State,
    navigation_preferences: navigation_preferences::State,
    navigation_current: crate::navigation_preferences::Navigation,
    navigation_local_serial: u64,
    shortcuts: shortcuts::Binding,
    saved_cameras: [Option<Camera>; 4],
    block_preview: Option<(DVec3, DVec3)>,
    brush_epoch: u64,
    view_serial: u64,
    materials: MaterialLibrary,
    log: VecDeque<LogEntry>,
    /// Changes that can invalidate an edit. Redraws are counted separately.
    scene_serial: u64,
    drawing: Drawing,
    /// Bumped when the camera is set from outside the viewport.
    camera_serial: u64,
    log_serial: u64,
    log_tool: Option<String>,
    outside_changes: outside_changes::OutsideChanges,
    in_outside_call: bool,
    acted_in_call: bool,
    /// How often previews ended because the scene was built again.
    scene_refreshes: u64,
    handled_input: Option<outside_changes::HandledInput>,
    outside_drafts: BTreeMap<&'static str, outside_changes::OutsideDraft>,
    replaced_drafts: BTreeSet<&'static str>,
    /// What the user had open when the call of an agent began.
    held_by_user: BTreeMap<&'static str, serde_json::Value>,
    /// How agents left what is on that a new preview turns off.
    outside_modes: BTreeMap<&'static str, String>,
    tint_choices: u64,
    shown_previews: shown_previews::ShownPreviews,
    applied_draft: Option<&'static str>,
    document_generation: u64,
    buffer_review_scope: String,
    compiling: bool,
    compilation: compilation::State,
    native_capture: native_capture::State,
    native_activity: Option<crate::runtime::native_activity::Client>,
    native_cleanup_error: Option<String>,
    installed_skies: std::cell::RefCell<installed_skies::InstalledSkies>,
    shown_instances: link_check::ShownInstances,
    content_epoch: u64,
    pending_launch: Option<LaunchOrigin>,
    pending_view: std::sync::Weak<compiler::Control>,
    launch_serial: u64,
    compiled: Option<CompiledMap>,
    compiled_visibility: compiled_visibility::State,
    compiled_details: compiled_details::State,
    detail_dictionary: detail_dictionary::State,
    baked_surfaces: baked_surfaces::State,
    compiled_prop_leaf_bounds: baked_prop_vertices::leaf_bounds::State,
    leak: Option<LeakRoute>,
    game_run: Option<game::Run>,
    game_exit_reported: bool,
    closing: bool,
    definitions: Arc<Catalog>,
    definitions_error: Option<String>,
    definitions_serial: u64,
    definitions_load: definitions::LoadState,
}

pub struct LaunchRequest {
    native: Option<crate::runtime::native_activity::Permit>,
    path_claims: crate::path_claims::Authority,
    artifact_claim: Option<crate::path_claims::Claim>,
    output_identity: compiler::FileIdentity,
    origin: LaunchOrigin,
    install: game::Install,
    bsp: PathBuf,
    instance_dependencies: Option<compiler::instances::DependencyGuard>,
    material_sources: Option<MaterialSources>,
    static_prop_sources: Option<StaticPropSources>,
}

#[derive(Clone)]
pub struct LaunchOrigin {
    generation: u64,
    static_props: bool,
    instances: bool,
    ticket: Arc<LaunchTicket>,
}

struct LaunchTicket {
    active: AtomicBool,
    cancelled: AtomicBool,
    content_changed: AtomicBool,
}

impl LaunchOrigin {
    fn verify_compiled_sources(
        &self,
        sources: Option<&StaticPropSources>,
        materials: Option<&MaterialSources>,
    ) -> Result<(), String> {
        if self.ticket.content_changed.load(Ordering::Acquire) {
            return Err("Content changed since compilation; compile again before launching".into());
        }
        if let Some(sources) = sources {
            sources.verify(&compiler::Control::default())?;
        }
        if let Some(error) =
            baked_build::material_source_issue(materials, &compiler::Control::default())
        {
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn retire(&self) {
        self.ticket.active.store(false, Ordering::Release);
    }
    pub(crate) fn active(&self) -> bool {
        self.ticket.active.load(Ordering::Acquire)
    }
    pub(crate) fn cancel(&self) {
        self.ticket.cancelled.store(true, Ordering::Release);
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.ticket.cancelled.load(Ordering::Acquire)
    }

    fn new(generation: u64) -> Self {
        Self {
            generation,
            static_props: false,
            instances: false,
            ticket: Arc::new(LaunchTicket {
                active: AtomicBool::new(true),
                cancelled: AtomicBool::new(false),
                content_changed: AtomicBool::new(false),
            }),
        }
    }
}

impl LaunchRequest {
    pub fn origin(&self) -> LaunchOrigin {
        self.origin.clone()
    }

    fn verify_instance_dependencies(&self) -> Result<(), String> {
        self.check_instance_dependencies(true)
    }

    fn check_instance_dependencies(&self, full: bool) -> Result<(), String> {
        if let Some(dependencies) = &self.instance_dependencies {
            let result = if full {
                dependencies.verify(&compiler::Control::default())
            } else {
                dependencies.verify_metadata()
            };
            result.map_err(|error|format!("Instance source/dependencies changed since compilation; compile again before launching: {error}"))?;
        }
        Ok(())
    }

    fn verify_compiled_sources(&self) -> Result<(), String> {
        self.origin.verify_compiled_sources(
            self.static_prop_sources.as_ref(),
            self.material_sources.as_ref(),
        )
    }

    fn checkpoint(&self, phase: game::LaunchCheckpoint) -> Result<(), String> {
        if self.origin.cancelled() {
            return Err("game launch cancelled".into());
        }
        if let Some(claim) = &self.artifact_claim {
            claim.destination().verify().map_err(|error| {
                format!("Compiled output binding changed; compile again before launching: {error}")
            })?;
        }
        self.output_identity.verify_metadata().map_err(|error| {
            format!("Compiled BSP changed; compile again before launching: {error}")
        })?;
        if phase == game::LaunchCheckpoint::Boundary {
            self.verify_instance_dependencies()?;
        } else {
            self.check_instance_dependencies(false)?;
        }
        self.verify_compiled_sources()?;
        if self.origin.cancelled() {
            return Err("game launch cancelled".into());
        }
        Ok(())
    }

    pub fn run(self) -> Result<game::Run, String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run_inner()))
            .unwrap_or_else(|_| Err("game launch panicked".into()))
    }

    fn run_inner(mut self) -> Result<game::Run, String> {
        self.checkpoint(game::LaunchCheckpoint::Boundary)?;
        let native = self.native.take();

        game::Run::launch_published(
            &self.install,
            &self.bsp,
            &self.output_identity,
            &self.path_claims,
            native,
            |phase| self.checkpoint(phase),
        )
    }
}

fn serialize_instance_child(vmf: &Vmf) -> Result<String, String> {
    use compiler::instances;
    let text = serialize_map(vmf)?;
    if text.len() > instances::MAX_FILE_BYTES {
        return Err("Child VMF exceeds 4 MiB".into());
    }
    let nodes = source_formats::keyvalues::parse_bounded(
        &text,
        instances::MAX_DEPTH,
        instances::MAX_FILE_NODES,
    )
    .map_err(|error| error.to_string())?;
    if Vmf::from_nodes(&nodes).map_err(|error| error.to_string())? != *vmf {
        return Err("Child serialization changed typed IDs, metadata or source fields".into());
    }
    Ok(text)
}

const SPAWN_EYE_HEIGHT: f64 = 64.0;
const SPAWN_MODEL_CLEARANCE: f64 = 48.0;

fn spawn_camera(document: &Document) -> Option<Camera> {
    let spawn = document.vmf().entities.iter().find(|entity| {
        entity
            .classname()
            .is_some_and(|class| class.to_ascii_lowercase().starts_with("info_player_"))
    })?;
    let origin = parse_vec3(spawn.properties.get("origin")?)?;
    let yaw = query::point_entity_angles(spawn)?.y.to_radians();
    let forward = DVec3::new(yaw.cos(), yaw.sin(), 0.0);
    let eye = origin + DVec3::Z * SPAWN_EYE_HEIGHT + forward * SPAWN_MODEL_CLEARANCE;
    let ahead = eye + forward;
    let camera = Camera::looking_at(eye.as_vec3(), ahead.as_vec3());
    camera.validate(1.0).ok()?;
    Some(camera)
}

fn serialize_map(vmf: &Vmf) -> Result<String, String> {
    map_core::editor_metadata::check_storage_limit(vmf)?;
    let text = vmf
        .try_write(&WriteOptions::default())
        .map_err(|error| error.to_string())?;
    Vmf::check_size(text.len() as u64).map_err(|error| error.to_string())?;
    Ok(text)
}

struct MapOutput {
    stage: source_formats::file_publication::StagedFile,
    claim: crate::path_claims::Claim,
}

impl MapOutput {
    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        self.stage
            .write_all(bytes)
            .and_then(|()| self.stage.sync_all())
            .map_err(|error| error.to_string())
    }

    fn commit(self) -> Result<(crate::path_claims::Claim, Option<String>), String> {
        let receipt = self.stage.commit().map_err(|error| error.to_string())?;
        self.claim.published(receipt.destination);
        Ok((self.claim, receipt.warning))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PictureSources {
    materials: u64,
    models: u64,
    content: u64,
}

impl Session {
    fn advance_content_epoch(&mut self) {
        self.clear_model_animation();
        self.content_epoch = self.content_epoch.wrapping_add(1);
        if let Some(origin) = &self.pending_launch
            && (origin.static_props || origin.instances)
        {
            origin.ticket.content_changed.store(true, Ordering::Release);
        }
    }

    fn static_prop_source_issue(&self, sources: Option<&StaticPropSources>) -> Option<String> {
        let sources = sources?;
        if sources.content_epoch != self.content_epoch {
            return Some("Content changed since static-prop compilation; compile again".into());
        }
        sources
            .guard
            .verify_resolved_sources(&sources.game, &compiler::Control::default())
            .err()
            .map(|error| {
                format!("Static-prop model/physics sources changed since compilation: {error}")
            })
    }

    pub(crate) fn use_application_native_activity(
        &mut self,
        client: crate::runtime::native_activity::Client,
    ) {
        assert!(self.native_activity.is_none());
        assert!(!self.launching() && !self.game_running() && !self.compiling());
        self.native_activity = Some(client);
    }

    pub fn native_activity_status(&self) -> serde_json::Value {
        self.native_activity.as_ref().map_or_else(
            || serde_json::json!({"managed":false,"available":true,"message":"Native activity availability is not tracked.","owner":null}),
            |client| {
                let mut status = client.status();
                status["managed"] = serde_json::json!(true);
                status
            },
        )
    }

    pub(crate) fn native_cleanup_result(&self) -> Result<(), String> {
        if let Some(error) = &self.native_cleanup_error {
            return Err(error.clone());
        }
        self.native_activity
            .as_ref()
            .map_or(Ok(()), |client| client.cleanup_result())
    }
    pub(crate) fn use_application_path_claims(&mut self, authority: crate::path_claims::Authority) {
        assert!(self.compiled.is_none());
        assert!(self.compilation.retained_pointfile.is_none());
        assert!(!self.compiling());
        self.file_claims.attach(authority);
    }

    pub fn new(game: Result<GameFs, String>) -> Self {
        Self::with_shared_content(SessionContent::new(game))
    }

    pub(crate) fn with_shared_content(content: SessionContent) -> Self {
        let camera = Camera::looking_at(
            DVec3::new(-512.0, -512.0, 384.0).as_vec3(),
            glam::Vec3::ZERO,
        );
        let mut session = Self {
            #[cfg(feature = "mcp")]
            ai_route: None,
            #[cfg(feature = "mcp")]
            assistant: assistant::State::default(),
            content_profiles: content_profiles::State::default(),
            content_refresh: content_refresh::State::default(),
            color_correction: color_correction::State::default(),
            reference_images: reference_images::State::default(),
            file_claims: crate::path_claims::Binding::default(),
            instance_contents: instance_contents::State::default(),
            rope_preview: ropes::State::default(),
            entity_graph: entity_graph::State::default(),
            geometry: previews::State::default(),
            compile_region: compile_region::State::default(),
            overlay: overlay::State::default(),
            cubemap_bindings: cubemap_bindings::State::default(),
            groups: groups::State::default(),
            layers: layers::State::default(),
            prefabs: prefabs::State::default(),
            game: content.game,
            portable_sources: portable_maps::Sources::default(),
            game_error: content.error,
            document: Document::empty(),
            history_actors: BTreeMap::new(),
            history_selections: BTreeMap::new(),
            history_save_serial: 0,
            path: None,
            selection: BTreeSet::new(),
            selection_filters: selection_filters::State::default(),
            selection_preferences: selection_preferences::State::default(),
            face_selection: BTreeSet::new(),
            connected_face_seed: None,
            single_brushes: BTreeSet::new(),
            face_mode: false,
            face_preview_serial: 0,
            terrain_triangle_highlight: None,
            terrain_point_faces: Vec::new(),
            terrain_triangle_serial: 0,
            terrain_strokes: terrain_strokes::State::default(),
            models: std::cell::RefCell::default(),
            model_browser: model_browser::State::default(),
            instance_reference: instance_reference::State::default(),
            instance_extraction: instance_extraction::State::default(),
            external_comparison: external_comparison::State::default(),
            sounds: sounds::State::default(),
            particles: particles::State::default(),
            placement: placement::State::default(),
            model_animation: model_animation::State::default(),
            model_attachments: model_attachments::State::default(),
            terrain_handles: terrain_handles::State::default(),
            surface_sample: None,
            recovery: recovery::State::default(),
            recent_maps: recent::Binding::default(),
            recent_operation: recent::State::default(),
            checks: checks::State::default(),
            material_search: material_search::State::default(),
            context: context::State::default(),
            measurements: measurements::State::default(),
            clip_tool: false,
            clip_terrain_mode: map_core::clip::TerrainMode::default(),
            clip_blend_mode: map_core::clip::TerrainBlendMode::default(),
            clip_partition_neighbors: false,
            clip_epoch: 0,
            clip_points: None,
            polygon_outline: Vec::new(),
            polygon_outline_closed: false,
            view_before_clip: None,
            clip_handles: clip_drag::Options::default(),
            clip_drag: None,
            transform_tool: TransformTool::default(),
            transform_pivot: transform_pivot::State::default(),
            surface_vertices: surface_vertex::State::default(),
            transform_drag: None,
            area_preview: None,
            area_serial: 0,
            pointfile: pointfiles::State::default(),
            volume: volume::State::default(),
            connection_draft: None,
            connection_serial: 0,
            rename_draft: None,
            rename_serial: 0,
            property_draft: None,
            typed_value: None,
            typed_value_serial: 0,
            bulk_entities: bulk_entities::State::default(),
            management_serial: 0,
            visibility_restore: None,
            working_region: working_region::State::default(),
            area_rule: map_core::region::Match::Intersecting,
            area_mode: SelectMode::Replace,
            interaction_epoch: 0,
            material_index: None,
            material_shaders: material_catalog::ShaderIndex::default(),
            material_reload: None,
            material_favorites: favorites::Binding::default(),
            color_palette: color_palette::Binding::default(),
            map_palette_scope: crate::recovery::unique_id(),
            material_recent: VecDeque::new(),
            camera,
            view_layout: view_layout::State::new(camera),
            view: ViewOptions::default(),
            flat_surface: render::SurfaceView::Wireframe,
            material_clock: None,
            fog_preview: fog::State::default(),
            sky3d_preview: sky3d_preview::State::default(),
            spatial: spatial::Settings::default(),
            workplane: workplane::State::default(),
            grid_preferences: grid_preferences::State::default(),
            pivot_preferences: pivot_preferences::State::default(),
            preview_preferences: preview_preferences::State::default(),
            workspace_preferences: workspace_preferences::State::default(),
            navigation_preferences: navigation_preferences::State::default(),
            navigation_current: Default::default(),
            navigation_local_serial: 0,
            shortcuts: shortcuts::Binding::default(),
            saved_cameras: [None; 4],
            block_preview: None,
            brush_epoch: 0,
            view_serial: 1,
            materials: MaterialLibrary::default(),
            log: VecDeque::new(),
            scene_serial: 1,
            drawing: Drawing::default(),
            camera_serial: 1,
            log_serial: 0,
            log_tool: None,
            outside_changes: outside_changes::OutsideChanges::default(),
            in_outside_call: false,
            acted_in_call: false,
            scene_refreshes: 0,
            handled_input: None,
            outside_drafts: BTreeMap::new(),
            replaced_drafts: BTreeSet::new(),
            held_by_user: BTreeMap::new(),
            outside_modes: BTreeMap::new(),
            tint_choices: 0,
            shown_previews: shown_previews::ShownPreviews::default(),
            applied_draft: None,
            document_generation: 0,
            buffer_review_scope: crate::recovery::unique_id(),
            compiling: false,
            compilation: compilation::State::default(),
            native_capture: native_capture::State::default(),
            native_activity: None,
            native_cleanup_error: None,
            content_epoch: 0,
            installed_skies: Default::default(),
            shown_instances: Default::default(),
            pending_launch: None,
            pending_view: Default::default(),
            launch_serial: 0,
            compiled: None,
            compiled_visibility: compiled_visibility::State::default(),
            compiled_details: compiled_details::State::default(),
            detail_dictionary: detail_dictionary::State::default(),
            baked_surfaces: baked_surfaces::State::default(),
            compiled_prop_leaf_bounds: baked_prop_vertices::leaf_bounds::State::default(),
            leak: None,
            game_run: None,
            game_exit_reported: false,
            closing: false,
            definitions: Arc::default(),
            definitions_error: None,
            definitions_serial: 0,
            definitions_load: definitions::LoadState::default(),
        };
        session.document.bind_outputs(session.definitions.clone());
        session.reseed_view_layout_cameras();
        session
    }

    pub fn game(&self) -> &GameFs {
        &self.game
    }

    pub fn game_error(&self) -> Option<&str> {
        self.game_error.as_deref()
    }

    pub fn definitions(&self) -> &Catalog {
        &self.definitions
    }

    pub fn picture_sources(&self) -> PictureSources {
        PictureSources {
            materials: self.materials.generation(),
            models: self.models.borrow().reload_generation(),
            content: self.content_epoch,
        }
    }

    pub fn build_content_epoch(&self) -> u64 {
        self.content_epoch
    }

    pub fn document_generation(&self) -> u64 {
        self.document_generation
    }

    pub fn entity_inspector(&self, id: u32) -> Result<inspector::Inspector, String> {
        let entity = self
            .document
            .entity(id)
            .ok_or_else(|| format!("no entity:{id}"))?;
        let class = entity
            .classname()
            .and_then(|name| self.definitions.class(name));
        let mut inspector = inspector::inspect(entity, class);
        inspector.helpers = Some(self.entity_helper_report(id)?);
        Ok(inspector)
    }

    pub fn apply_material(
        &mut self,
        actor: Actor,
        targets: &[map_core::edit::FaceTarget],
        material: &str,
    ) -> Result<usize, String> {
        let changed = self.edit(actor, &format!("apply {material}"), |tx| {
            map_core::edit::set_material(tx, targets, material)
        })?;
        if changed > 0 {
            self.remember_material(material);
        }
        Ok(changed)
    }

    fn remember_material(&mut self, material: &str) {
        self.view_serial += 1;
        let material = crate::material_favorites::canonical_name(material)
            .unwrap_or_else(|_| material.trim().to_ascii_lowercase());
        self.material_recent.retain(|name| *name != material);
        self.material_recent.push_front(material);
        self.material_recent.truncate(32);
    }

    pub fn material_catalog(
        &mut self,
        query: &str,
        group: &str,
        offset: usize,
        limit: usize,
    ) -> Result<crate::materials::Catalog, String> {
        let favorites = self.material_favorites_snapshot();
        self.material_catalog_with_favorites(query, group, offset, limit, &favorites)
    }

    pub fn material_catalog_with_favorites(
        &mut self,
        query: &str,
        group: &str,
        offset: usize,
        limit: usize,
        favorites: &crate::material_favorites::Snapshot,
    ) -> Result<crate::materials::Catalog, String> {
        self.material_catalog_filtered_with_favorites(
            query,
            group,
            offset,
            limit,
            &crate::materials::CatalogFilter::default(),
            favorites,
        )
    }

    pub fn face_mode(&self) -> bool {
        self.face_mode
    }

    pub fn set_face_mode(&mut self, enabled: bool) {
        self.clear_component_edit();
        if self.face_mode != enabled {
            self.face_mode = enabled;
            if enabled && self.clip_tool {
                self.clip_tool = false;
                self.view_serial += 1;
            }
            if enabled && self.spatial.draw_block {
                self.spatial.draw_block = false;
                self.view_serial += 1;
            }
            self.selection.clear();
            self.face_selection.clear();
            self.single_brushes.clear();
            self.changed();
        }
    }

    pub fn switch_selection_mode(&mut self, faces: bool) {
        if self.face_mode == faces {
            self.set_face_mode(faces);
        } else if faces {
            self.select_faces_of_selection();
        } else {
            self.select_owners_of_faces();
        }
    }

    fn select_owners_of_faces(&mut self) {
        let brushes_only =
            self.object_selection_mode() == selection_filters::ObjectSelectionMode::Solids;
        let whole_entities = self
            .face_selection
            .iter()
            .filter(|face| !self.single_brushes.contains(&face.solid))
            .filter_map(|face| self.document.owner_of_solid(face.solid))
            .collect::<BTreeSet<_>>();
        let owners = self
            .face_selection
            .iter()
            .filter_map(|face| {
                let owner = self.document.owner_of_solid(face.solid)?;
                Some(if brushes_only || !whole_entities.contains(&owner) {
                    ObjectId::Solid(face.solid)
                } else {
                    owner
                })
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        self.set_face_mode(false);
        let _ = self.select_exact(&owners, SelectMode::Replace);
    }

    pub fn select_faces_of_selection(&mut self) {
        if self.face_mode {
            return;
        }
        let vmf = self.document.vmf();
        let world = vmf
            .world
            .solids
            .iter()
            .filter(|solid| self.selection.contains(&ObjectId::Solid(solid.id)));
        let selection = &self.selection;
        let owned = vmf.entities.iter().flat_map(|entity| {
            let whole = selection.contains(&ObjectId::Entity(entity.id));
            entity
                .solids
                .iter()
                .filter(move |solid| whole || selection.contains(&ObjectId::Solid(solid.id)))
        });
        let faces = world
            .chain(owned)
            .flat_map(|solid| {
                solid.sides.iter().map(|side| FaceId {
                    solid: solid.id,
                    side: side.id,
                })
            })
            .collect::<Vec<_>>();
        let single_brushes = self
            .selection
            .iter()
            .filter_map(|id| match id {
                ObjectId::Solid(solid) => Some(*solid),
                ObjectId::Entity(_) => None,
            })
            .collect();
        self.set_face_mode(true);
        let _ = self.select_faces(&faces, SelectMode::Replace);
        self.single_brushes = single_brushes;
    }

    pub fn selected_faces(&self) -> Vec<FaceId> {
        self.face_selection.iter().copied().collect()
    }

    pub fn single_selected_face(&self) -> Option<FaceId> {
        self.face_selection
            .first()
            .copied()
            .filter(|_| self.face_selection.len() == 1)
    }

    fn committed_selection_ready(&self, action: &str) -> Result<(), String> {
        self.ensure_not_closing()?;
        self.inspection_viewport_ready(action)?;
        if self.geometry.entity_placement.has_draft()
            || self.geometry.rope_placement.has_draft()
            || self.geometry.instance_collapse.worker.busy()
            || self.has_face_preview()
            || self.geometry.carving.preview.is_some()
            || self.terrain_removal_preview_token().is_some()
            || !std::ptr::eq(self.render_document(), &self.document)
        {
            return Err(format!(
                "Finish or cancel active geometry drafts before {action}"
            ));
        }
        Ok(())
    }

    fn keep_single_brushes_of(&mut self, faces: &BTreeSet<FaceId>) {
        if !self.single_brushes.is_empty() {
            let brushes = faces.iter().map(|face| face.solid).collect::<BTreeSet<_>>();
            self.single_brushes.retain(|brush| brushes.contains(brush));
        }
    }

    pub fn select_faces(&mut self, faces: &[FaceId], mode: SelectMode) -> Result<(), String> {
        for face in faces {
            if surface::side(&self.document, *face).is_none() {
                return Err(format!("solid {} has no side {}", face.solid, face.side));
            }
        }
        let mut next = self.face_selection.clone();
        match mode {
            SelectMode::Replace => next = faces.iter().copied().collect(),
            SelectMode::Add => next.extend(faces),
            SelectMode::Remove => faces.iter().for_each(|face| {
                next.remove(face);
            }),
            SelectMode::Toggle => faces.iter().for_each(|face| {
                if !next.remove(face) {
                    next.insert(*face);
                }
            }),
        }
        if mode == SelectMode::Replace {
            self.single_brushes.clear();
        } else {
            self.keep_single_brushes_of(&next);
        }
        if next != self.face_selection || !self.face_mode || !self.selection.is_empty() {
            self.face_mode = true;
            if self.clip_tool {
                self.clip_tool = false;
                self.view_serial += 1;
            }
            if self.spatial.draw_block {
                self.spatial.draw_block = false;
                self.view_serial += 1;
            }
            self.selection.clear();
            self.face_selection = next;
            self.changed();
        }
        Ok(())
    }

    pub fn shared_material(&self) -> Option<String> {
        let mut materials: Box<dyn Iterator<Item = &str>> = if self.face_mode {
            Box::new(
                self.face_selection
                    .iter()
                    .filter_map(|face| map_core::surface::side(&self.document, *face))
                    .map(|side| side.material.as_str()),
            )
        } else {
            let vmf = self.document.vmf();
            let world = vmf
                .world
                .solids
                .iter()
                .filter(|solid| self.selection.contains(&ObjectId::Solid(solid.id)));
            let entities = vmf
                .entities
                .iter()
                .filter(|entity| self.selection.contains(&ObjectId::Entity(entity.id)))
                .flat_map(|entity| &entity.solids);
            Box::new(
                world
                    .chain(entities)
                    .flat_map(|solid| &solid.sides)
                    .map(|side| side.material.as_str()),
            )
        };
        let first = materials.next()?;
        materials
            .all(|material| material.eq_ignore_ascii_case(first))
            .then(|| first.to_ascii_lowercase())
    }

    pub fn material_targets(&self) -> Vec<map_core::edit::FaceTarget> {
        if self.face_mode {
            self.face_selection
                .iter()
                .map(|face| map_core::edit::FaceTarget::Side {
                    solid: face.solid,
                    side: face.side,
                })
                .collect()
        } else {
            self.selected_ids()
                .into_iter()
                .map(map_core::edit::FaceTarget::Object)
                .collect()
        }
    }

    pub fn has_face_preview(&self) -> bool {
        self.geometry.face_preview.is_some()
    }

    pub fn face_preview_token(&self) -> Option<u64> {
        self.geometry
            .face_preview
            .as_ref()
            .map(|preview| preview.token)
    }

    pub fn check_face_preview_token(&self, token: Option<u64>) -> Result<(), String> {
        if token.is_none()
            && self
                .geometry
                .face_preview
                .as_ref()
                .is_some_and(|preview| preview.terrain_context.is_some())
        {
            return Err("Terrain context previews require their exact preview token".into());
        }
        if token.is_none()
            && self
                .geometry
                .face_preview
                .as_ref()
                .is_some_and(|preview| preview.atlas.is_some())
        {
            return Err("Atlas previews require their exact preview token".into());
        }
        if token.is_some() && self.face_preview_token() != token {
            return Err("Face preview was closed or replaced".into());
        }
        Ok(())
    }

    pub fn preview_side(&self, face: FaceId) -> Option<&source_formats::vmf::Side> {
        if self.face_terrain_context_error().is_some() {
            return None;
        }
        surface::side(&self.geometry.face_preview.as_ref()?.document, face)
    }

    pub fn preview_faces(&self) -> Vec<FaceId> {
        self.geometry
            .face_preview
            .as_ref()
            .map(|preview| preview.edits.iter().map(|(face, _)| *face).collect())
            .unwrap_or_default()
    }

    pub fn face_preview_document(&self) -> Option<&Document> {
        if self.face_terrain_context_error().is_some() {
            return None;
        }
        self.geometry
            .face_preview
            .as_ref()
            .map(|preview| &preview.document)
    }

    pub fn cancel_face_preview(&mut self) {
        if self.has_atlas_face_preview() {
            return;
        }
        self.clear_face_preview();
    }

    fn clear_face_preview(&mut self) {
        if self.geometry.face_preview.take().is_some() {
            self.scene_serial += 1;
        }
    }

    pub fn edit_faces(
        &mut self,
        actor: Actor,
        faces: &[FaceId],
        patch: SurfaceEdit,
        fit: bool,
        preview: bool,
    ) -> Result<usize, String> {
        if faces.is_empty() {
            return Err("select at least one face".into());
        }
        let mut edits = Vec::new();
        for face in faces.iter().copied().collect::<BTreeSet<_>>() {
            let side = surface::side(&self.document, face)
                .ok_or_else(|| format!("solid {} has no side {}", face.solid, face.side))?;
            let name = patch
                .material
                .as_deref()
                .unwrap_or(&side.material)
                .to_owned();
            let mut patch = patch.clone();
            if fit || patch.justify_u.is_some() || patch.justify_v.is_some() {
                let material = self.material_preview(&name)?;
                if material.missing {
                    return Err(format!(
                        "cannot place {name}: texture dimensions unavailable"
                    ));
                }
                if fit {
                    patch.fit = Some([material.width, material.height]);
                }
                if let Some((placement, _)) = patch.justify_u {
                    patch.justify_u = Some((placement, material.width));
                }
                if let Some((placement, _)) = patch.justify_v {
                    patch.justify_v = Some((placement, material.height));
                }
            }
            edits.push((face, patch));
        }
        self.preview_or_apply_faces(actor, edits, preview)
    }

    fn preview_or_apply_faces(
        &mut self,
        actor: Actor,
        edits: Vec<(FaceId, SurfaceEdit)>,
        preview: bool,
    ) -> Result<usize, String> {
        self.preview_or_apply_faces_with_context(actor, edits, preview, None)
    }

    fn preview_or_apply_faces_with_context(
        &mut self,
        actor: Actor,
        edits: Vec<(FaceId, SurfaceEdit)>,
        preview: bool,
        terrain_context: Option<Arc<clipping::context::Context>>,
    ) -> Result<usize, String> {
        if preview {
            let mut document = self.document.preview_snapshot();
            let changed = document
                .edit("preview face settings", |tx| {
                    edits.iter().try_fold(0, |count, (face, patch)| {
                        surface::edit_faces(tx, &[*face], patch).map(|changed| count + changed)
                    })
                })
                .map_err(|error| error.to_string())?;
            if let Some(context) = &terrain_context {
                context.current(self)?;
                context.verify()?;
            }
            self.clear_geometry_previews_except(&[previews::Kind::Face, previews::Kind::Paint]);

            self.clear_volume_selection();
            self.clip_tool = false;

            self.cancel_area_selection();
            self.view_serial += 1;
            self.face_preview_serial += 1;
            self.geometry.face_preview = Some(FacePreview {
                token: self.face_preview_serial,
                document,
                edits,
                terrain_mask_token: None,
                atlas: None,
                terrain_context,
                render_error: None,
            });
            self.scene_serial += 1;
            Ok(changed)
        } else {
            self.apply_face_edits_with_context(actor, edits, terrain_context)
        }
    }

    fn apply_face_edits(
        &mut self,
        actor: Actor,
        edits: Vec<(FaceId, SurfaceEdit)>,
    ) -> Result<usize, String> {
        self.apply_face_edits_with_context(actor, edits, None)
    }

    fn apply_face_edits_with_context(
        &mut self,
        actor: Actor,
        edits: Vec<(FaceId, SurfaceEdit)>,
        terrain_context: Option<Arc<clipping::context::Context>>,
    ) -> Result<usize, String> {
        if self.has_atlas_face_preview() {
            return Err("An atlas preview is active. Apply or cancel it in atlas fitting, or Preview a replacement before applying other face settings.".into());
        }
        let label = edits
            .iter()
            .find_map(|(_, patch)| patch.terrain.as_ref())
            .map(|operation| match operation {
                map_core::displacement::Operation::Resolution(_) => "change terrain resolution",
                map_core::displacement::Operation::Sewn(_) => "sew terrain edges",
                map_core::displacement::Operation::Subdivided(_) => "subdivide terrain base cage",
                map_core::displacement::Operation::Collision(_) => "edit terrain collision",
                map_core::displacement::Operation::Smoothing(_) => "edit terrain border smoothing",
                map_core::displacement::Operation::TriangleTags { .. } => {
                    "edit terrain triangle tags"
                }
                map_core::displacement::Operation::Sculpt { .. } => "sculpt terrain",
                map_core::displacement::Operation::Masked { operation, .. } => {
                    match operation.as_ref() {
                        map_core::displacement::Operation::Sculpt { .. } => {
                            "sculpt selected terrain vertices"
                        }
                        map_core::displacement::Operation::Stroke { .. } => {
                            "edit selected terrain stroke"
                        }
                        _ => "blend selected terrain vertices",
                    }
                }
                map_core::displacement::Operation::Blend { .. } => "edit terrain blend",
                map_core::displacement::Operation::Stroke { .. } => "edit terrain brush stroke",
                map_core::displacement::Operation::VertexMove { .. } => {
                    "move selected terrain vertices"
                }
                map_core::displacement::Operation::VertexSet { .. } => {
                    "set terrain vertex positions"
                }
            })
            .unwrap_or_else(|| {
                if edits.iter().all(|(_, patch)| patch.changes_only_lighting()) {
                    "change face lighting"
                } else {
                    "change face textures"
                }
            });
        let changed = self.edit(actor, label, |tx| {
            let changed = edits.iter().try_fold(0, |count, (face, patch)| {
                surface::edit_faces(tx, &[*face], patch).map(|changed| count + changed)
            })?;
            if let Some(context) = &terrain_context {
                context.verify().map_err(EditError::Invalid)?;
            }
            Ok(changed)
        })?;
        self.cancel_face_preview();
        if changed > 0 {
            for (_, patch) in edits {
                if let Some(material) = patch.material {
                    self.remember_material(&material);
                }
            }
        }
        Ok(changed)
    }

    pub fn commit_face_preview(&mut self, actor: Actor) -> Result<usize, String> {
        self.check_atlas_face_commit(actor)?;
        self.require_own_gesture("terrain_stroke")?;
        self.require_own_gesture("terrain_drag")?;
        self.applied_draft = Some("faces");
        if let Some((context, edits, mask)) =
            self.geometry.face_preview.as_ref().and_then(|preview| {
                preview.terrain_context.as_ref().map(|context| {
                    (
                        context.clone(),
                        preview.edits.clone(),
                        preview.terrain_mask_token,
                    )
                })
            })
        {
            context.current(self)?;
            context.verify()?;
            let changed = self.apply_face_edits_with_context(actor, edits, Some(context))?;
            if let Some(token) = mask {
                self.refresh_terrain_mask_after_commit(token);
            }
            return Ok(changed);
        }
        let preview = self
            .geometry
            .face_preview
            .take()
            .ok_or("no face preview to apply")?;
        self.scene_serial += 1;
        let changed = self.apply_face_edits(actor, preview.edits)?;
        if let Some(token) = preview.terrain_mask_token {
            self.refresh_terrain_mask_after_commit(token);
        }
        Ok(changed)
    }

    pub fn set_entity_component(
        &mut self,
        actor: Actor,
        id: u32,
        key: &str,
        index: usize,
        value: &str,
    ) -> Result<(), String> {
        let inspector = self.entity_inspector(id)?;
        let field = inspector
            .properties
            .iter()
            .find(|field| field.key.eq_ignore_ascii_case(key))
            .ok_or_else(|| format!("unknown property {key}"))?;
        if !matches!(
            field.control,
            inspector::Control::Vector | inspector::Control::Color
        ) {
            return Err(format!("{key} has no editable components"));
        }
        let mut components: Vec<String> =
            field.value.split_whitespace().map(str::to_owned).collect();
        let component = components
            .get_mut(index)
            .ok_or_else(|| format!("invalid component {index} for {key}"))?;
        let number = value
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("{value:?} is not a number"))?;
        if field.control == inspector::Control::Color {
            let max = if field.kind == "color1" { 1.0 } else { 255.0 };
            if number < 0.0
                || index < 3 && (number > max || field.kind == "color255" && number.fract() != 0.0)
            {
                return Err("color component is out of range".into());
            }
        }
        *component = value.into();
        self.set_entity_properties(actor, id, &[(key.into(), Some(components.join(" ")))])
    }

    pub fn material_preview(&self, name: &str) -> Result<MaterialPreview, String> {
        self.material_preview_channel(name, MaterialPreviewChannel::Color)
    }

    pub fn search_entity_classes(
        &self,
        query: &str,
        kind: Option<ClassKind>,
        limit: usize,
    ) -> Vec<&fgd::Class> {
        let query = query.to_ascii_lowercase();
        self.definitions
            .classes()
            .filter(|class| {
                kind.is_none_or(|kind| class.kind == kind)
                    && (class.name.to_ascii_lowercase().contains(&query)
                        || class.description.to_ascii_lowercase().contains(&query))
            })
            .take(limit.min(1000))
            .collect()
    }

    pub fn definitions_error(&self) -> Option<&str> {
        self.definitions_error.as_deref()
    }

    pub fn definitions_serial(&self) -> u64 {
        self.definitions_serial
    }

    fn install_definitions(&mut self, catalog: Catalog) {
        self.definitions = Arc::new(catalog);
        self.document.bind_outputs(self.definitions.clone());
        self.definitions_error = None;
        self.definitions_serial += 1;
        if let Some(origin) = &self.pending_launch
            && origin.instances
        {
            origin.ticket.content_changed.store(true, Ordering::Release);
        }
    }

    pub fn set_definitions(&mut self, actor: Actor, catalog: Catalog) {
        let count = catalog.classes().count();
        if let Some(config) = &mut self.content_profiles.current {
            config.fgd = catalog.sources.last().cloned();
        }
        self.clear_paint_stroke();
        self.install_definitions(catalog);
        self.changed();
        self.log(actor, format!("loaded {count} entity classes"));
        self.remember_current_map_context();
        self.content_sources_changed(None);
    }

    pub fn report_definitions_error(&mut self, error: String) {
        self.record_definitions_error(Actor::User, error);
    }

    pub fn placement_origin(&self) -> DVec3 {
        let position = self
            .camera
            .plane_point((0.0, 0.0), 1.0, self.spatial.elevation as f32)
            .unwrap_or(self.camera.position + self.camera.forward() * 128.0)
            .as_dvec3();
        self.spatial.snap_point(position)
    }

    fn entity_class(
        &self,
        classname: &str,
        kind: ClassKind,
    ) -> Result<Option<&fgd::Class>, String> {
        let class = self.definitions.class(classname);
        if let Some(class) = class
            && class.kind != kind
        {
            return Err(format!(
                "{} is a {} entity class",
                class.name,
                class.kind.label()
            ));
        }
        Ok(class)
    }

    fn entity_properties(
        &self,
        classname: &str,
        kind: ClassKind,
        properties: BTreeMap<String, String>,
    ) -> Result<(String, Vec<(String, String)>), String> {
        let class = self.entity_class(classname, kind)?;
        let water_box = compiler::WaterBox::for_class(classname);
        if water_box.is_some() && kind != ClassKind::Solid {
            return Err(format!("{classname} needs a brush. Use Tie to entity…"));
        }
        let classname = water_box.map_or_else(
            || class.map_or(classname, |class| class.name.as_str()),
            |water| water.classname,
        );
        if classname.trim().is_empty() {
            return Err("classname must not be empty".into());
        }
        let mut values = if water_box.is_some() {
            BTreeMap::new()
        } else {
            class.map_or_else(BTreeMap::new, |class| class.defaults())
        };
        if values
            .keys()
            .any(|key| map_core::editor_metadata::is_storage_key(key))
        {
            return Err(
                "Editor metadata storage is reserved; remove it from entity defaults".into(),
            );
        }
        let dynamic = map_core::light::is_dynamic(classname);
        if dynamic
            && properties
                .keys()
                .any(|key| key.eq_ignore_ascii_case("pitch"))
        {
            values.retain(|key, _| !key.eq_ignore_ascii_case("angles"));
        }
        let mut given = BTreeSet::new();
        for (key, value) in properties {
            if !given.insert(key.to_ascii_lowercase()) {
                return Err(format!("duplicate {classname} property {key}"));
            }
            if key.eq_ignore_ascii_case("classname") {
                if !value.eq_ignore_ascii_case(classname) {
                    return Err("classname property conflicts with the chosen class".into());
                }
                continue;
            }
            self.validate_property(classname, &key, Some(&value))?;
            let name = if water_box.is_some() {
                if values.keys().any(|name| name.eq_ignore_ascii_case(&key)) {
                    return Err(format!("duplicate {classname} property {key}"));
                }
                key
            } else {
                class
                    .and_then(|class| class.property(&key))
                    .map_or(key, |property| property.name.clone())
            };
            values.insert(name, value);
        }
        if let Some(water) = water_box {
            for (key, value) in water.defaults() {
                if !values.keys().any(|name| {
                    name.eq_ignore_ascii_case(key)
                        || key == "angles" && name.eq_ignore_ascii_case("angle")
                }) {
                    values.insert(key.into(), value.into());
                }
            }
        }
        let values: Vec<_> = values.into_iter().collect();
        if dynamic
            && !values.iter().any(|(key, value)| {
                (key.eq_ignore_ascii_case("angles") || key.eq_ignore_ascii_case("pitch"))
                    && map_core::light::parameter_name(value).is_some()
            })
        {
            source_formats::bsp::dynamic_light_angles(&values)
                .map_err(|error| error.to_string())?;
        }
        Ok((classname.into(), values))
    }

    pub(crate) fn template_field(classname: &str, key: &str, value: &str, kind_name: &str) -> bool {
        if let Some((_, expected)) = compiler::instances::entity_parameter(classname, key, value) {
            return kind_name == expected;
        }
        map_core::light::parameter_name(value).is_some()
            && compiler::instances::runtime_class(classname)
            && !key.eq_ignore_ascii_case("vscripts")
            && !key.eq_ignore_ascii_case("thinkfunction")
            && !key.eq_ignore_ascii_case("classname")
    }

    fn validate_property_edit(
        &self,
        classname: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        use source_formats::vmf::outputs::{self, Key};

        self.validate_property(classname, key, value)?;
        if !classname.eq_ignore_ascii_case("worldspawn")
            && outputs::classify(
                &classname.to_ascii_lowercase(),
                self.definitions.class(classname),
                key,
                value.unwrap_or_default(),
            ) == Key::Output
        {
            return Err(format!("{key} is an output. Edit it in Connections."));
        }
        Ok(())
    }

    fn validate_property(
        &self,
        classname: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        if key.trim().is_empty() {
            return Err("property name must not be empty".into());
        }
        if map_core::editor_metadata::is_storage_key(key) {
            return Err("Editor metadata storage is reserved; use its dedicated operation".into());
        }
        source_formats::keyvalues::validate_string(key).map_err(|error| error.to_string())?;
        if let Some(value) = value {
            source_formats::keyvalues::validate_string(value)
                .map_err(|error| format!("{key}: {error}"))?;
        }
        if classname.eq_ignore_ascii_case("worldspawn")
            && key.eq_ignore_ascii_case(compiler::GENERATED_DETAIL_LIGHTING_TINT_KEY)
        {
            compiler::validate_generated_detail_lighting_tint(value)?;
        }
        let liquid = inspector::LiquidField::from_key(key)
            .filter(|_| classname.eq_ignore_ascii_case("worldspawn"));
        if let Some(field) = liquid {
            field.validate(value)?;
        }
        if let Some(value) = value
            && let Some(lightmap) = inspector::prop_lightmap_key(classname, key)
            && compiler::instances::static_prop_parameter(classname, key, value).is_none()
        {
            compiler::static_props::lightmap_value(lightmap, value)?;
        }
        if let Some(property) = self
            .definitions
            .class(classname)
            .and_then(|class| class.property(key))
        {
            if property.read_only {
                return Err(format!("{key} is read-only"));
            }
            if let Some(value) = value
                && liquid != Some(inspector::LiquidField::Damping)
                && !Self::template_field(classname, key, value, &property.kind)
            {
                property.validate(value)?;
            }
        }
        if let Some(value) = value
            && (key.eq_ignore_ascii_case("origin") || key.eq_ignore_ascii_case("angles"))
            && fgd::vector(value, 3).is_none()
            && compiler::instances::entity_parameter(classname, key, value).is_none()
        {
            return Err(format!("{key} expects three finite coordinates"));
        }
        Ok(())
    }

    pub fn create_entity(
        &mut self,
        actor: Actor,
        classname: &str,
        origin: Option<DVec3>,
        properties: BTreeMap<String, String>,
    ) -> Result<ObjectId, String> {
        let (classname, properties) =
            self.entity_properties(classname, ClassKind::Point, properties)?;
        let property = properties
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("origin"));
        let origin = if property.is_some_and(|(key, value)| {
            compiler::instances::entity_parameter(&classname, key, value).is_some()
        }) {
            if origin.is_some() {
                return Err(
                    "Supply either a fixed origin or an instance parameter for origin".into(),
                );
            }
            None
        } else {
            Some(
                origin
                    .or_else(|| {
                        property
                            .and_then(|(_, value)| fgd::vector(value, 3))
                            .map(|value| DVec3::new(value[0], value[1], value[2]))
                    })
                    .unwrap_or_else(|| self.placement_origin()),
            )
        };
        if origin.is_some_and(|point| !point.is_finite()) {
            return Err("origin expects three finite coordinates".into());
        }
        let id = self.edit(actor, &format!("create {classname}"), |tx| {
            map_core::edit::create_entity(tx, &classname, origin, &properties, Vec::new())
        })?;
        self.select(&[id], SelectMode::Replace)?;
        Ok(id)
    }

    pub fn set_entity_properties(
        &mut self,
        actor: Actor,
        entity: u32,
        changes: &[(String, Option<String>)],
    ) -> Result<(), String> {
        let changes = self.checked_entity_property_changes(entity, changes)?;
        let rename = self.plan_name_change(entity, &changes)?;
        let label = self.property_edit_label(entity, &changes);
        let Some(plan) = &rename else {
            return self.edit(actor, &label, |tx| {
                map_core::edit::set_properties(tx, entity, &changes)
            });
        };
        let new_names = NewNames::Planned(&plan.recipients_in_instances);
        self.edit_with_names(actor, &label, new_names, |tx| {
            map_core::references::apply(tx, plan, false)?;
            map_core::edit::set_properties(tx, entity, &changes)
        })
    }

    fn property_edit_label(&self, entity: u32, changes: &[(String, Option<String>)]) -> String {
        let [(key, value)] = changes else {
            return "edit entity properties".into();
        };
        let Some(source) = self.document.entity(entity) else {
            return "edit entity properties".into();
        };
        let class = source.classname().unwrap_or("entity");
        let property = self
            .definitions()
            .class(class)
            .and_then(|class| class.property(key));
        let property = crate::inspector::label(key, property);
        let owner = source
            .properties
            .get("targetname")
            .filter(|name| !name.is_empty())
            .unwrap_or(class);
        let action = if value.is_some() { "set" } else { "remove" };
        format!("{action} {property} of {owner}")
    }

    fn world_brush_ids(&self, ids: &[ObjectId]) -> Result<Vec<u32>, String> {
        self.require_root_objects(ids)?;
        ids.iter()
            .map(|id| match id {
                ObjectId::Solid(id) => Ok(*id),
                ObjectId::Entity(_) => Err(format!(
                    "{} is not a world brush",
                    crate::identity::id_string(*id)
                )),
            })
            .collect()
    }

    pub fn create_player_current(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        speed: u32,
        yaw: f64,
    ) -> Result<ObjectId, String> {
        use map_core::liquid::MAX_WATER_CURRENT_SPEED;
        use map_core::subobject::MAX_SOLIDS;
        use placement::TRIGGER_MATERIAL;
        use source_formats::bsp::{contents, surf};

        if speed == 0 || f64::from(speed) > MAX_WATER_CURRENT_SPEED {
            return Err(format!(
                "Set a speed from 1 to {MAX_WATER_CURRENT_SPEED} HU/s."
            ));
        }
        if !(-360.0..=360.0).contains(&yaw) {
            return Err("Set a yaw from -360 to 360 degrees.".into());
        }
        if ids.is_empty() || ids.len() > MAX_SOLIDS {
            return Err(format!(
                "Select 1 to {MAX_SOLIDS} world water or slime brushes."
            ));
        }
        let solids = self.world_brush_ids(ids)?;
        let mut seen = HashSet::new();
        for &id in &solids {
            if !seen.insert(id) {
                return Err(format!("Pool brush {id} occurs more than once."));
            }
            let solid = self
                .document
                .solid(id)
                .ok_or_else(|| format!("Missing pool brush {id}"))?;
            compiler::validate_pool_brush(self.document.vmf(), solid, self.game())?;
        }
        let mut materials = compiler::materials::Materials::for_geometry(self.game());
        let index = materials.load(TRIGGER_MATERIAL)?;
        let material = materials.get(index);
        if !material.unsupported_flags.is_empty() {
            return Err(format!(
                "{TRIGGER_MATERIAL}: {}",
                material.unsupported_flags.join(", ")
            ));
        }
        if material.surface & surf::TRIGGER == 0
            || material.contents != contents::SOLID
            || material.draws
        {
            return Err(format!(
                "{TRIGGER_MATERIAL} must be a non-drawing solid trigger material."
            ));
        }
        let classname = "trigger_push";
        self.entity_class(classname, ClassKind::Solid)?;
        let properties: [(String, String); 5] = [
            ("spawnflags".into(), "1".into()),
            ("StartDisabled".into(), "0".into()),
            ("alternateticksfix".into(), "0".into()),
            ("pushdir".into(), format!("0 {yaw} 0")),
            ("speed".into(), speed.to_string()),
        ];
        for (key, value) in &properties {
            self.validate_property(classname, key, Some(value))?;
        }
        let entity = self.edit(actor, "create player current", |tx| {
            let volumes = solids
                .iter()
                .map(|&id| map_core::edit::copy_brush_volume(tx, id, TRIGGER_MATERIAL))
                .collect::<Result<_, _>>()?;
            map_core::edit::create_entity(tx, classname, None, &properties, volumes)
        })?;
        self.select(&[entity], SelectMode::Replace)?;
        Ok(entity)
    }

    pub fn tie_to_entity(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        classname: &str,
        properties: BTreeMap<String, String>,
    ) -> Result<ObjectId, String> {
        let solids = self.world_brush_ids(ids)?;
        let (classname, mut properties) =
            self.entity_properties(classname, ClassKind::Solid, properties)?;
        if compiler::WaterBox::for_class(&classname).is_some()
            && !properties
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("origin"))
        {
            let (mins, maxs) = query::bounds_of(&self.document, ids)
                .ok_or("Cannot derive the water volume origin from selected brush bounds")?;
            let origin = (mins + maxs) * 0.5;
            if !origin.is_finite() {
                return Err("origin expects three finite coordinates".into());
            }
            properties.push(("origin".into(), source_formats::vmf::format_vec3(origin)));
        }
        let id = self.edit(actor, &format!("tie to {classname}"), |tx| {
            map_core::edit::tie_to_entity(tx, &solids, &classname, &properties)
        })?;
        self.select(&[id], SelectMode::Replace)?;
        Ok(id)
    }

    pub fn move_to_world(&mut self, actor: Actor, entity: u32) -> Result<Vec<ObjectId>, String> {
        self.move_entities_to_world(actor, &[ObjectId::Entity(entity)])
    }

    fn has_entity_edit_draft(&self) -> bool {
        self.property_draft.is_some()
            || self.rename_draft.is_some()
            || self.connection_draft.is_some()
            || self.model_browser.has_draft()
            || self.particles.has_draft()
            || self.sounds.has_draft()
            || self.bulk_entities.is_some()
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map_or_else(
            || "untitled.vmf".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        if self.document.is_dirty() {
            format!("{name} *")
        } else {
            name
        }
    }

    pub fn scene_serial(&self) -> u64 {
        self.scene_serial + self.drawing.scene
    }

    pub fn edited_scene_serial(&self) -> u64 {
        self.scene_serial
    }

    pub fn camera_serial(&self) -> u64 {
        self.camera_serial
    }

    pub fn log_serial(&self) -> u64 {
        self.log_serial
    }

    pub fn log(&mut self, actor: Actor, text: impl Into<String>) {
        if self.log.len() == LOG_LENGTH {
            self.log.pop_front();
        }
        self.log.push_back(LogEntry {
            actor,
            text: text.into(),
            at: Instant::now(),
            tool: self.log_tool.clone().filter(|_| actor == Actor::Agent),
        });
        self.log_serial += 1;
        self.count_action(actor);
    }

    pub(crate) fn set_log_tool(&mut self, tool: Option<String>) {
        self.log_tool = tool;
    }

    /// Most recent first.
    pub fn recent_log(&self) -> impl Iterator<Item = &LogEntry> {
        self.log.iter().rev()
    }

    fn changed(&mut self) {
        self.connected_face_seed = None;
        self.materials
            .retain_sky_family(self.document.vmf().world.properties.get("skyname"));
        self.preflight_sky3d_preview();
        self.overlay.context_changed();
        self.cubemap_bindings.context_changed();
        self.refresh_scene();
    }

    fn refresh_scene(&mut self) {
        self.scene_refreshes += 1;
        self.clear_geometry_previews_except(&[previews::Kind::Paint]);
        self.clear_volume_selection();

        self.cancel_area_selection();
        self.view_serial += 1;
        if self.clip_tool && !self.can_clip_selection() {
            self.clip_tool = false;
            self.view_serial += 1;
        }
        self.scene_serial += 1;
    }

    fn ensure_not_closing(&self) -> Result<(), String> {
        if self.closing {
            return Err("the editor is closing".into());
        }
        Ok(())
    }

    fn ensure_discardable(
        &self,
        discard_changes: bool,
        review: Option<&BufferReplacementReview>,
    ) -> Result<(), String> {
        self.ensure_not_closing()?;
        if let Some(review) = review {
            self.ensure_buffer_replacement_review(review)?;
        }
        if !discard_changes
            && review.map_or_else(
                || self.document_close_review().requires_discard(),
                BufferReplacementReview::requires_discard,
            )
        {
            return Err(format!(
                "{} has unsaved changes or pending drafts. Save, apply or cancel them first, or pass discard_changes to discard them",
                self.title()
            ));
        }
        Ok(())
    }

    fn replace_document(
        &mut self,
        document: Document,
        path: Option<PathBuf>,
        camera: Option<Camera>,
    ) -> Result<(), String> {
        let camera = self.replacement_camera(&document, camera)?;
        let game = self.prepare_map_asset_game(&self.game, document.vmf().assets.as_deref())?;
        self.adopt_document(document, path, camera, game);
        Ok(())
    }

    fn replacement_camera(
        &self,
        document: &Document,
        camera: Option<Camera>,
    ) -> Result<Camera, String> {
        let camera = match camera {
            Some(camera) => camera,
            None => Camera::from_vmf(document.vmf())?.unwrap_or_else(|| {
                spawn_camera(document).unwrap_or_else(|| {
                    let bounds =
                        self.object_bounds_in(document, &document.objects().collect::<Vec<_>>());
                    bounds.map_or(self.camera, |(lo, hi)| {
                        Camera::overview(lo.as_vec3(), hi.as_vec3())
                    })
                })
            }),
        };
        camera.validate(1.0)?;
        Ok(camera)
    }

    fn adopt_document(
        &mut self,
        mut document: Document,
        path: Option<PathBuf>,
        camera: Camera,
        game: Arc<GameFs>,
    ) {
        self.portable_sources = portable_maps::Sources::default();
        if !Arc::ptr_eq(&self.game, &game) {
            self.game = game;
            self.reset_mounted_content_assets();
            self.content_sources_changed(None);
        }
        self.reset_rope_preview();
        self.retire_document_drafts();
        self.reference_images = reference_images::State::default();
        self.clear_external_comparison();
        self.entity_graph = entity_graph::State::default();
        self.reset_compiled_details();
        self.reset_baked_surfaces();
        self.reset_sky3d_preview();
        self.native_capture.invalidate();
        self.surface_sample = None;
        self.material_search.report = None;
        self.workplane.reset_document();
        self.visibility_restore = None;
        self.working_region = working_region::State::default();
        self.camera = camera;
        document.bind_outputs(self.definitions.clone());
        self.document = document;
        self.history_actors.clear();
        self.history_selections.clear();
        self.reset_fog_preview();
        self.saved_cameras = [None; 4];
        self.document_generation += 1;
        #[cfg(feature = "mcp")]
        self.assistant.replace_document();
        self.compiled = None;
        self.compiled_visibility = compiled_visibility::State::default();
        self.compiled_prop_leaf_bounds = baked_prop_vertices::leaf_bounds::State::default();
        self.compilation.retained_pointfile = None;
        self.file_claims.source = None;
        self.leak = None;
        self.reset_pointfile();
        self.path = path;
        self.reset_recovery_document();
        self.selection.clear();
        self.face_selection.clear();
        self.single_brushes.clear();
        self.camera_serial += 1;
        self.changed();
        self.reseed_view_layout_cameras();
    }

    pub fn open(
        &mut self,
        actor: Actor,
        path: &Path,
        discard_changes: bool,
    ) -> Result<String, String> {
        self.open_inner(actor, path, discard_changes, true, None)
    }

    pub(crate) fn open_workspace_candidate(
        &mut self,
        actor: Actor,
        path: &Path,
    ) -> Result<String, String> {
        self.open_inner(actor, path, true, false, None)
    }

    fn open_inner(
        &mut self,
        actor: Actor,
        path: &Path,
        discard_changes: bool,
        remember: bool,
        review: Option<&BufferReplacementReview>,
    ) -> Result<String, String> {
        self.ensure_discardable(discard_changes, review)?;
        let start = Instant::now();
        let destination = source_formats::file_publication::BoundDestination::capture(
            path,
            source_formats::file_publication::Policy::FollowSource,
        )
        .map_err(|error| format!("{}: {error}", path.display()))?;
        let claim = self.file_claims.source(destination.clone())?;
        let prepared = recent::PreparedMap::load(destination, &compiler::Control::default())?;
        let message = format!(
            "opened {} ({} brushes, {} entities) in {:.0?}",
            file_label(path),
            prepared.document.vmf().world.solids.len(),
            prepared.document.vmf().entities.len(),
            start.elapsed()
        );
        self.replace_document(prepared.document, Some(path.to_owned()), prepared.camera)?;
        self.update_recovery_path(prepared.recovery);
        self.restore_recent_map_context(claim.destination().physical_path(), remember);
        self.file_claims.source = Some(claim);
        if remember {
            self.remember_recent_map();
        }
        self.log(actor, &message);
        Ok(message)
    }

    pub fn new_map(&mut self, actor: Actor, discard_changes: bool) -> Result<(), String> {
        self.new_map_inner(actor, discard_changes, None)
    }

    fn new_map_inner(
        &mut self,
        actor: Actor,
        discard_changes: bool,
        review: Option<&BufferReplacementReview>,
    ) -> Result<(), String> {
        self.ensure_discardable(discard_changes, review)?;
        self.replace_document(
            Document::empty(),
            None,
            Some(Camera::looking_at(
                glam::Vec3::new(-512.0, -512.0, 384.0),
                glam::Vec3::ZERO,
            )),
        )?;
        self.log(actor, "new map");
        Ok(())
    }

    /// Saves to `path`, or to the current file. Writes a temporary file
    /// first so a failed write never truncates the map.
    pub fn save(&mut self, actor: Actor, path: Option<&Path>) -> Result<PathBuf, String> {
        #[cfg(feature = "mcp")]
        self.check_ai_mutation()?;
        self.ensure_not_closing()?;
        self.ensure_partitions_resolved()?;
        self.ensure_entity_placement_resolved()?;
        self.ensure_entity_gallery_resolved()?;
        self.ensure_bulk_entities_resolved()?;
        self.ensure_rename_decided()?;
        let explicit_destination = path.is_some();
        let path = path
            .map(Path::to_owned)
            .or_else(|| self.path.clone())
            .ok_or("the map has no file name yet; give a path")?;
        let source = self.preview_source();
        let mut vmf = self.document.snapshot_for_save();
        let destination = match &self.file_claims.source {
            Some(claim) if !explicit_destination => claim.destination(),
            _ => source_formats::file_publication::BoundDestination::capture(
                &path,
                source_formats::file_publication::Policy::FollowSource,
            )
            .map_err(|error| format!("{}: {error}", path.display()))?,
        };
        let (claim, recovery_path, warnings, game) =
            self.publish_map_text(destination, |session, output| {
                let package = session.refresh_portable_map(&mut vmf, &path)?;
                let game = session.prepare_map_asset_game(&session.game, vmf.assets.as_deref())?;
                let text =
                    serialize_map(&vmf).map_err(|error| format!("Cannot save map: {error}"))?;
                output.write(text.as_bytes())?;
                if let Some(package) = package {
                    package.verify()?;
                }
                Ok(game)
            })?;
        self.file_claims.source = Some(claim);
        self.document.set_map_assets(vmf.assets);
        if !Arc::ptr_eq(&self.game, &game) {
            self.game = game;
            self.reset_mounted_content_assets();
            self.content_sources_changed(None);
        }
        self.document.bump_map_version();
        self.document.mark_saved();
        self.history_save_serial += 1;
        self.path = Some(path.clone());
        self.update_recovery_path(recovery_path);
        self.remember_saved_map();
        if self.preview_source() == source {
            self.follow_save();
        } else {
            self.changed();
        }
        self.log(actor, format!("saved {}", file_label(&path)));
        for warning in warnings {
            self.log(actor, format!("{}: {warning}", path.display()));
        }
        Ok(path)
    }

    fn reserve_map_output(
        &self,
        destination: &source_formats::file_publication::BoundDestination,
    ) -> Result<MapOutput, String> {
        let claim = self.file_claims.source(destination.clone())?;
        let stage = destination
            .stage()
            .map_err(|error| format!("{}: {error}", destination.authored_path().display()))?;
        Ok(MapOutput { stage, claim })
    }

    fn publish_map_text<T>(
        &mut self,
        destination: source_formats::file_publication::BoundDestination,
        prepare: impl FnOnce(&Self, &mut MapOutput) -> Result<T, String>,
    ) -> Result<
        (
            crate::path_claims::Claim,
            recovery::PathMetadata,
            Vec<String>,
            T,
        ),
        String,
    > {
        let path = destination.authored_path();
        destination
            .verify()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let recovery_path = recovery::PathMetadata::from_destination(&destination)?;
        let mut output = self.reserve_map_output(&destination)?;
        let backup = self.backup_before_save(&destination, &recovery_path);
        let publication = prepare(self, &mut output)
            .and_then(|prepared| output.commit().map(|receipt| (receipt, prepared)));
        let ((claim, warning), prepared) = match publication {
            Ok(result) => result,
            Err(error) => {
                let _ =
                    self.finish_save_backup(backup.as_ref().ok().and_then(Option::as_ref), false);
                return Err(format!("{}: {error}", path.display()));
            }
        };
        let retention_error = self
            .finish_save_backup(backup.as_ref().ok().and_then(Option::as_ref), true)
            .err();
        let backup_error = backup.err().or(retention_error);
        let mut warnings = Vec::new();
        if let Some(error) = backup_error {
            warnings.push(format!("Previous-file backup failed: {error}"));
        }
        warnings.extend(warning);
        Ok((claim, recovery_path, warnings, prepared))
    }

    /// Runs one undoable edit and logs it under `label`.
    pub fn edit<R>(
        &mut self,
        actor: Actor,
        label: &str,
        f: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<R, String> {
        self.edit_as_shown(actor, label, NewNames::Unplanned, None, f)
    }

    fn edit_with_names<R>(
        &mut self,
        actor: Actor,
        label: &str,
        new_names: NewNames<'_>,
        f: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<R, String> {
        self.edit_as_shown(actor, label, new_names, None, f)
    }

    /// Applies only what a preview has shown.
    fn edit_as_shown<R>(
        &mut self,
        actor: Actor,
        label: &str,
        new_names: NewNames<'_>,
        previewed: Option<Previewed<'_>>,
        f: impl FnOnce(&mut Transaction) -> Result<R, EditError>,
    ) -> Result<R, String> {
        #[cfg(feature = "mcp")]
        self.check_ai_mutation()?;
        let before = self.document.revision();
        let discarded = self
            .document
            .redo_steps()
            .iter()
            .map(|step| step.id())
            .collect::<Vec<_>>();
        let selected = self.selection.clone();
        let links = LinkCheck {
            file: MapFile {
                definitions: &self.definitions,
                path: self.path.as_deref(),
                claims: &self.file_claims,
            },
        };
        let result = self
            .document
            .edit_with_finalizer(label, f, |tx, _| {
                if previewed.is_some_and(|previewed| tx.document().vmf() != previewed.map) {
                    return Err(EditError::Invalid(DIFFERS_FROM_PREVIEW.into()));
                }
                let reach = previewed.and_then(|previewed| previewed.reach);
                links.check(tx, new_names, reach).map(|_| ())
            })
            .map_err(|e| e.to_string())?;
        if self.document.revision() != before {
            for id in discarded {
                self.history_actors.remove(&id);
                self.history_selections.remove(&id);
            }
            self.history_actors.insert(self.document.revision(), actor);
            self.keep_selection_for_undo(selected);
            self.prune_selection();
            self.changed();
            self.log(actor, label);
        }
        Ok(result)
    }

    pub fn undo(&mut self, actor: Actor) -> Option<String> {
        let step = self.document.undo()?;
        let label = step.label.clone();
        let id = step.id();
        self.prune_selection();
        if self.selection.is_empty()
            && !self.face_mode
            && let Some(selected) = self.history_selections.get(&id)
        {
            self.selection.clone_from(selected);
            self.prune_selection();
        }
        self.changed();
        self.log(actor, format!("undo {label}"));
        Some(label)
    }

    pub fn redo(&mut self, actor: Actor) -> Option<String> {
        let label = self.document.redo()?.label.clone();
        self.prune_selection();
        self.changed();
        self.log(actor, format!("redo {label}"));
        Some(label)
    }

    fn keep_selection_for_undo(&mut self, selected: BTreeSet<ObjectId>) {
        let Some(step) = self.document.undo_steps().last() else {
            return;
        };
        let replaces_objects = step
            .object_changes()
            .any(|(_, kind)| kind != ChangeKind::Modified);
        if replaces_objects && !selected.is_empty() {
            self.history_selections.insert(step.id(), selected);
        }
    }

    fn prune_selection(&mut self) {
        self.prune_editor_visibility();
        let doc = &self.document;
        self.selection.retain(|&id| match id {
            ObjectId::Solid(solid) => map_core::subobject::solid(doc, solid).is_ok(),
            ObjectId::Entity(_) => doc.contains(id),
        });
        let mut faces = std::mem::take(&mut self.face_selection);
        faces.retain(|face| surface::side(doc, *face).is_some());
        self.keep_single_brushes_of(&faces);
        self.face_selection = faces;
    }

    pub fn selection(&self) -> &BTreeSet<ObjectId> {
        &self.selection
    }

    pub fn selection_stamp(&self) -> String {
        self.selection_stamp_in(self.document_generation)
    }

    fn selection_stamp_in(&self, context: u64) -> String {
        format!(
            "{}:{}:{:?}:{:?}",
            context, self.face_mode, self.selection, self.face_selection
        )
    }

    pub fn selected_ids(&self) -> Vec<ObjectId> {
        self.selection.iter().copied().collect()
    }

    pub fn select(&mut self, ids: &[ObjectId], mode: SelectMode) -> Result<(), String> {
        let units = ids.iter().map(|&id| vec![id]).collect::<Vec<_>>();
        self.select_object_units(&units, mode)
    }

    pub fn select_grouped(&mut self, ids: &[ObjectId], mode: SelectMode) -> Result<(), String> {
        if !self.view.tool_textures {
            self.hidden_tool_brushes();
        }
        let units = self.group_selection_units(ids);
        self.select_object_units(&units, mode)
    }

    pub fn select_listed(&mut self, ids: &[ObjectId], mode: SelectMode) -> Result<(), String> {
        if !matches!(mode, SelectMode::Toggle | SelectMode::Remove) {
            return self.select(ids, mode);
        }
        let mut whole = Vec::new();
        let mut single_brushes = Vec::new();
        for &id in ids {
            let selected_brushes = match id {
                ObjectId::Entity(entity) if !self.selection.contains(&id) => self
                    .document
                    .entity(entity)
                    .into_iter()
                    .flat_map(|entity| &entity.solids)
                    .map(|solid| ObjectId::Solid(solid.id))
                    .filter(|solid| self.selection.contains(solid))
                    .collect(),
                _ => Vec::new(),
            };
            if selected_brushes.is_empty() {
                whole.push(id);
            } else {
                single_brushes.extend(selected_brushes);
            }
        }
        if !single_brushes.is_empty() {
            self.select_exact(&single_brushes, SelectMode::Remove)?;
        }
        if whole.is_empty() {
            Ok(())
        } else {
            self.select(&whole, mode)
        }
    }

    fn select_exact(&mut self, ids: &[ObjectId], mode: SelectMode) -> Result<(), String> {
        self.select_object_units(&[ids.to_vec()], mode)
    }

    fn select_object_units(
        &mut self,
        units: &[Vec<ObjectId>],
        mode: SelectMode,
    ) -> Result<(), String> {
        let ids: BTreeSet<_> = units.iter().flatten().copied().collect();
        if let Some(missing) = ids.iter().find(|&&id| !self.selection_contains(id)) {
            return Err(format!("{missing} does not exist"));
        }
        self.clear_component_edit();
        let before = self.selection.clone();
        let was_face_mode = self.face_mode;
        self.face_mode = false;
        self.face_selection.clear();
        self.single_brushes.clear();
        match mode {
            SelectMode::Replace => self.selection = ids.clone(),
            SelectMode::Add => self.selection.extend(&ids),
            SelectMode::Remove => ids.iter().for_each(|id| {
                self.selection.remove(id);
            }),
            SelectMode::Toggle => units.iter().for_each(|unit| {
                if unit.iter().all(|id| self.selection.contains(id)) {
                    for id in unit {
                        self.selection.remove(id);
                    }
                } else {
                    self.selection.extend(unit);
                }
            }),
        }
        let owners = self
            .selection
            .iter()
            .filter_map(|id| match id {
                ObjectId::Entity(id) => Some(*id),
                _ => None,
            })
            .collect::<HashSet<_>>();
        self.selection.retain(|id| !matches!(id, ObjectId::Solid(solid)
            if matches!(self.document.owner_of_solid(*solid), Some(ObjectId::Entity(entity)) if owners.contains(&entity))));
        if self.selection != before || was_face_mode {
            self.changed();
        }
        Ok(())
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    /// Moves the viewport camera from outside the viewport.
    pub fn set_camera(&mut self, camera: Camera) {
        if let Err(error) = self.try_set_camera(camera) {
            self.reject_view_camera(error);
        }
    }

    pub fn try_set_camera(&mut self, camera: Camera) -> Result<(), String> {
        let cameras = self.view_camera_candidates(camera)?;
        let previous = self.camera;
        self.saved_cameras[self.camera.projection.index()] = Some(self.camera);
        self.camera = camera;
        self.view_layout.cameras = cameras;
        self.view_layout.serial += 1;
        self.view_layout.error = None;
        self.cancel_block_preview();
        self.clip_epoch += 1;
        self.interaction_camera_changed();
        self.camera_serial += 1;
        self.working_region_camera_changed(previous);
        Ok(())
    }

    /// Records the viewport's own camera movement.
    pub fn publish_camera(&mut self, camera: Camera) {
        if self.camera == camera {
            return;
        }
        let cameras = match self.view_camera_candidates(camera) {
            Ok(cameras) => cameras,
            Err(error) => {
                self.reject_view_camera(error);
                return;
            }
        };
        let previous = self.camera;
        if self.camera != camera {
            self.interaction_camera_changed();
        }
        self.camera = camera;
        self.view_layout.cameras = cameras;
        self.view_layout.serial += 1;
        self.view_layout.error = None;
        self.working_region_camera_changed(previous);
    }

    pub fn skybox_preview(&mut self) -> Option<Arc<render::sky::Skybox>> {
        let name = self.document.vmf().world.properties.get("skyname")?.trim();
        if name.is_empty() {
            return None;
        }
        Some(self.materials.skybox(&self.game, name))
    }

    pub fn view(&self) -> ViewOptions {
        ViewOptions {
            fog: None,
            sky_fog_initial_radial_context: self.fog_preview_settings().initial_radial_context,
            grid_size: self.spatial.grid_size as f32,
            grid_visible: self.spatial.grid_visible,
            grid_elevation: self.spatial.elevation as f32,
            workplane: self.workplane.guide(),
            block_preview: self
                .block_preview
                .map(|(mins, maxs)| [mins.as_vec3(), maxs.as_vec3()]),
            clip_preview: self
                .geometry
                .clip_preview
                .as_ref()
                .filter(|_| self.working_selection_visible())
                .map(|preview| render::ClipGuide {
                    normal: preview.plane.normal.as_vec3(),
                    distance: preview.plane.dist as f32,
                    bounds: preview.bounds.map(|point| point.as_vec3()),
                }),
            transform_handles: self
                .linked_path_guide()
                .or_else(|| self.terrain_move_guide())
                .or_else(|| self.clip_guide())
                .or_else(|| self.component_guide())
                .or_else(|| self.transform_guide()),
            area_preview: self.area_preview.as_ref().map(|preview| render::AreaGuide {
                corners: [
                    preview.start.ndc().as_vec2(),
                    Pointer {
                        position: preview.end,
                        ..preview.start
                    }
                    .ndc()
                    .as_vec2(),
                ],
                contained: preview.rule == map_core::region::Match::Contained,
                camera: preview.camera,
                aspect: preview.start.size.0 as f32 / preview.start.size.1 as f32,
            }),
            paint_preview: self.paint_stroke().map(|stroke| render::PaintGuide {
                center: stroke.cursor.as_vec2(),
                radius: stroke.spec.radius as f32,
                size: stroke.spec.pointer.size,
                camera: stroke.spec.camera,
            }),
            brush_preview: self.terrain_brush_guide(),
            ..self.view
        }
    }

    /// Changes each time that somebody chooses whether the selection is tinted.
    pub fn tint_choices(&self) -> u64 {
        self.tint_choices
    }

    pub fn set_view(&mut self, view: ViewOptions) -> Result<(), String> {
        self.ensure_not_closing()?;
        self.validate_view_update(view, &self.camera())?;
        let fog = self.fog_preview_settings();
        if fog.enabled {
            fog.channel.validate(view.scene_display)?;
        }
        let previous = self.view();
        if previous == view {
            return Ok(());
        }
        if previous.scene_display != view.scene_display {
            self.resolve_scene_display_for_render(view, &self.camera())?;
        }
        if previous.selection_tint != view.selection_tint {
            self.tint_choices += 1;
        }
        if view.surface != render::SurfaceView::Textured {
            self.material_clock = None;
        }
        let mut without_guides = view;
        without_guides.selection_tint = previous.selection_tint;
        without_guides.leak_path = previous.leak_path;
        if without_guides == previous {
            self.view = view;
            self.drawing.view += 1;
            return Ok(());
        }
        let mut without_resource_changes = view;
        without_resource_changes.instance_contents = previous.instance_contents;
        without_resource_changes.entity_images = previous.entity_images;
        without_resource_changes.additive_sprite_guides = previous.additive_sprite_guides;
        without_resource_changes.entity_model_guides = previous.entity_model_guides;
        without_resource_changes.authored_models = previous.authored_models;
        without_resource_changes.sprite_resources = previous.sprite_resources;
        without_resource_changes.entity_helpers = previous.entity_helpers;
        without_resource_changes.selection_bounds = previous.selection_bounds;
        without_resource_changes.selection_tint = previous.selection_tint;
        without_resource_changes.normal_maps = previous.normal_maps;
        without_resource_changes.surface_shading = previous.surface_shading;
        without_resource_changes.lighting_preview = previous.lighting_preview;
        without_resource_changes.lighting_channel = previous.lighting_channel;
        without_resource_changes.lighting_sky_ambient = previous.lighting_sky_ambient;
        without_resource_changes.lighting_quality = previous.lighting_quality;
        without_resource_changes.lighting_exposure_ev = previous.lighting_exposure_ev;
        without_resource_changes.material_animation_time = previous.material_animation_time;
        without_resource_changes.fx_entity_index = previous.fx_entity_index;
        without_resource_changes.fx_updates = previous.fx_updates;
        without_resource_changes.fx_jitter = previous.fx_jitter;
        without_resource_changes.fx_shape = previous.fx_shape;
        without_resource_changes.particle_preview = previous.particle_preview;
        without_resource_changes.particle_time = previous.particle_time;
        without_resource_changes.scene_display = previous.scene_display;
        if without_resource_changes == previous {
            self.view = view;
            self.preflight_rope_preview();
            self.view_serial += 1;
            return Ok(());
        }
        self.restore_clip_drag();
        self.clear_component_drag();
        if self.view.tool_textures != view.tool_textures
            && (self.component_picking().is_some() || !self.component_selection().is_empty())
        {
            self.scene_serial += 1;
        }
        if self.view.tool_textures != view.tool_textures
            || self.view.rope_preview != view.rope_preview
        {
            self.cancel_area_selection();
            self.clear_volume_selection();
        }
        if self.view.sky_channel != view.sky_channel {
            self.scene_serial += 1;
        }
        let rope_changed = self.view.rope_preview != view.rope_preview;
        self.view = view;
        self.preflight_rope_preview();
        if rope_changed {
            self.rope_preview_view_changed(view.rope_preview);
        }
        self.refresh_component_origin();
        self.view_serial += 1;
        Ok(())
    }

    pub fn view_serial(&self) -> u64 {
        self.view_serial + self.drawing.view
    }

    pub(crate) fn edited_view_serial(&self) -> u64 {
        self.view_serial
    }

    pub fn camera_for_projection(&self, projection: Projection) -> Camera {
        self.camera_for_projection_with_selection(projection, true)
    }

    fn camera_for_projection_with_selection(
        &self,
        projection: Projection,
        selection: bool,
    ) -> Camera {
        if projection == self.camera.projection {
            return self.camera;
        }
        if let Some(camera) = self.saved_cameras[projection.index()] {
            return camera;
        }
        let bounds = selection
            .then(|| {
                if self.face_mode {
                    self.selection_bounds()
                } else {
                    self.framing_bounds_in(&self.document, &self.selected_ids(), None)
                }
            })
            .flatten()
            .or_else(|| {
                self.framing_bounds_in(
                    &self.document,
                    &self.document.objects().collect::<Vec<_>>(),
                    None,
                )
            });
        let (mins, maxs) = bounds.unwrap_or((DVec3::splat(-384.0), DVec3::splat(384.0)));
        if projection == Projection::Perspective {
            Camera::overview(mins.as_vec3(), maxs.as_vec3())
        } else {
            Camera::planar(
                projection,
                ((mins + maxs) * 0.5).as_vec3(),
                ((maxs - mins).max_element() as f32 * 1.2).max(512.0),
            )
        }
    }

    pub fn set_projection(&mut self, actor: Actor, projection: Projection) {
        if let Err(error) = self.try_set_projection(actor, projection) {
            self.reject_view_camera(error);
        }
    }

    pub fn try_set_projection(
        &mut self,
        actor: Actor,
        projection: Projection,
    ) -> Result<(), String> {
        self.try_set_camera(self.camera_for_projection(projection))?;
        self.log(actor, format!("{} view", projection.name()));
        Ok(())
    }

    pub fn frame_selection(&mut self, actor: Actor, aspect: f32) -> Result<(), String> {
        self.preflight_instance_contents();
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("Viewport aspect must be positive and finite".into());
        }
        let bounds = self.view_framing_bounds();
        let (mins, maxs) = bounds.ok_or("No objects to frame")?;
        let camera = self
            .camera
            .frame_bounds(mins.as_vec3(), maxs.as_vec3(), aspect.max(0.01));
        camera.validate(aspect)?;
        self.try_set_camera(camera)?;
        self.log(actor, "framed objects");
        Ok(())
    }

    pub fn selection_bounds(&self) -> Option<(DVec3, DVec3)> {
        self.selection_bounds_in(&self.document)
    }

    fn selection_bounds_in(&self, document: &Document) -> Option<(DVec3, DVec3)> {
        if !self.face_mode {
            return self.object_bounds_in(document, &self.selected_ids());
        }
        query::union(self.face_selection.iter().filter_map(|selected| {
            let solid = surface::solid(document, selected.solid)?;
            query::face_bounds(solid, selected.side)
        }))
    }

    pub fn spatial(&self) -> spatial::Settings {
        self.spatial
    }

    pub fn set_block_drawing(&mut self, actor: Actor, enabled: bool) -> Result<(), String> {
        self.set_spatial(
            actor,
            spatial::Update {
                draw_block: Some(enabled),
                ..Default::default()
            },
        )
    }

    pub fn set_spatial(&mut self, actor: Actor, update: spatial::Update) -> Result<(), String> {
        let request_top =
            update.draw_block == Some(true) && self.camera.projection == Projection::Perspective;
        let settings = self.spatial.updated(update)?;
        if settings == self.spatial && !request_top {
            return Ok(());
        }
        let camera = request_top
            .then(|| self.camera_for_projection_with_selection(Projection::Top, !self.face_mode));
        if let Some(camera) = camera {
            self.view_camera_candidates(camera)?;
        }
        self.spatial = settings;
        if settings.draw_block {
            self.geometry.paint.enabled = false;
            self.clip_tool = false;
            self.set_face_mode(false);
        }
        if let Some(camera) = camera {
            self.try_set_camera(camera)?;
            self.log(actor, format!("{} view", Projection::Top.name()));
        }
        use previews::Kind;
        self.clear_geometry_previews_except(if settings.draw_block {
            &[Kind::Face, Kind::Paint]
        } else {
            &[Kind::Face, Kind::Paint, Kind::Primitive]
        });

        self.clear_volume_selection();

        self.cancel_area_selection();
        self.view_serial += 1;
        self.log(
            actor,
            format!(
                "grid {} · snapping {} · brush depth {}",
                settings.grid_size,
                if settings.snap { "on" } else { "off" },
                settings.depth
            ),
        );
        Ok(())
    }

    pub fn block_preview(&self) -> Option<(DVec3, DVec3)> {
        self.block_preview
    }

    pub fn preview_block(&mut self, mins: DVec3, maxs: DVec3) -> Result<(), String> {
        spatial::validate_bounds(mins, maxs)?;
        self.clear_geometry_previews_except(&[
            previews::Kind::Block,
            previews::Kind::Clip,
            previews::Kind::Transform,
            previews::Kind::Face,
            previews::Kind::Paint,
        ]);

        self.clear_volume_selection();
        self.brush_epoch += u64::from(self.in_outside_call);
        if self.block_preview != Some((mins, maxs)) {
            self.block_preview = Some((mins, maxs));
            self.view_serial += 1;
        }
        Ok(())
    }

    pub fn cancel_block_preview(&mut self) {
        self.brush_epoch += 1;
        self.clear_block_preview();
    }

    pub fn clear_block_preview(&mut self) {
        if self.block_preview.take().is_some() {
            self.view_serial += 1;
        }
    }

    pub fn brush_epoch(&self) -> u64 {
        self.brush_epoch
    }

    pub fn drawn_block_bounds(
        &self,
        projection: Projection,
        start: DVec2,
        end: DVec2,
        elevation: Option<f64>,
        depth: Option<f64>,
    ) -> Result<(DVec3, DVec3), String> {
        let settings = self.spatial.updated(spatial::Update {
            elevation,
            depth,
            ..spatial::Update::default()
        })?;
        settings.block_bounds(projection, start, end)
    }

    pub fn add_view_block(
        &mut self,
        actor: Actor,
        camera: Camera,
        material: &str,
    ) -> Result<ObjectId, String> {
        const EDGE: f64 = 128.0;
        if camera.projection != Projection::Perspective {
            return Err("Choose Perspective to add a brush at the centre of the view".into());
        }
        let (origin, direction) = camera.ray(0.0, 0.0, 1.0);
        let ray = Ray {
            origin: origin.as_dvec3(),
            direction: direction.as_dvec3(),
        };
        let hit = self.pick_for_view(&ray, &camera, self.view(), Default::default(), false)?;
        let half = DVec3::splat(EDGE / 2.0);
        let centre = match hit {
            Some(hit) => self.spatial.snap_point(hit.point) + DVec3::Z * half.z,
            None => self.spatial.snap_point(ray.origin + ray.direction * 384.0),
        };
        self.create_block(actor, centre - half, centre + half, material, false)
    }

    pub fn create_block(
        &mut self,
        actor: Actor,
        mins: DVec3,
        maxs: DVec3,
        material: &str,
        snap: bool,
    ) -> Result<ObjectId, String> {
        let (mins, maxs) = if snap {
            (self.spatial.snap_point(mins), self.spatial.snap_point(maxs))
        } else {
            (mins, maxs)
        };
        spatial::validate_bounds(mins, maxs)?;
        let id = self.edit(actor, "create block", |tx| {
            let id = map_core::edit::create_block(tx, mins, maxs, material)?;
            let ObjectId::Solid(solid) = id else {
                unreachable!()
            };
            map_core::transform::validated_geometry(tx.document().solid(solid).unwrap())?;
            Ok(id)
        })?;
        self.select(&[id], SelectMode::Replace)?;
        Ok(id)
    }

    pub fn selection_pivot(&self, ids: &[ObjectId]) -> Result<DVec3, String> {
        let (mins, maxs) = self.pivot_bounds(ids)?;
        let center = (mins + maxs) * 0.5;
        crate::pivot_preferences::validate_point(center)?;
        Ok(center)
    }

    pub(super) fn selection_bottom(&self, ids: &[ObjectId]) -> Result<DVec3, String> {
        let (mins, _) = self.pivot_bounds(ids)?;
        Ok(self.selection_pivot(ids)?.with_z(mins.z))
    }

    fn pivot_bounds(&self, ids: &[ObjectId]) -> Result<(DVec3, DVec3), String> {
        if ids.is_empty() {
            return Err("Select objects to transform".into());
        }
        let display = self.display_bounds_in(&self.document);
        let mut bounds = Vec::with_capacity(ids.len());
        for &id in ids {
            if !self.selection_contains(id) {
                return Err(format!("{id} does not exist"));
            }
            let (mins, maxs) = display
                .get(&id)
                .copied()
                .or_else(|| map_core::query::bounds(&self.document, id))
                .ok_or_else(|| format!("{id} has no valid bounds for a transform pivot"))?;
            if !mins.is_finite() || !maxs.is_finite() || !mins.cmple(maxs).all() {
                return Err(format!("{id} has no valid bounds for a transform pivot"));
            }
            bounds.push((mins, maxs));
        }
        map_core::query::union(bounds)
            .ok_or_else(|| "Selected objects have no valid bounds".to_owned())
    }

    fn transform_targets(ids: &[ObjectId]) -> Vec<ObjectId> {
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn move_objects(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        offset: DVec3,
        texture_lock: bool,
    ) -> Result<Vec<ObjectId>, String> {
        let ids = Self::transform_targets(ids);
        let objects = crate::count::count(ids.len(), "object", "objects");
        self.edit(actor, &format!("move {objects}"), |tx| {
            map_core::edit::translate(tx, &ids, offset, texture_lock)
        })?;
        Ok(ids)
    }

    pub fn transform_objects(
        &mut self,
        actor: Actor,
        ids: &[ObjectId],
        mut transform: map_core::edit::Transform,
        pivot: Option<DVec3>,
    ) -> Result<DVec3, String> {
        let ids = Self::transform_targets(ids);
        let center = self.selection_pivot(&ids)?;
        transform.pivot = pivot.unwrap_or(center);
        let mut operations = [
            ("move", transform.translation != DVec3::ZERO),
            ("rotate", transform.rotation != DVec3::ZERO),
            ("scale", transform.scale != DVec3::ONE),
            ("mirror", transform.reflection.into_iter().any(|axis| axis)),
            (
                "shear",
                transform.shear.is_some_and(|shear| shear.factor != 0.0),
            ),
        ]
        .into_iter()
        .filter_map(|(operation, active)| active.then_some(operation));
        let operation = match (operations.next(), operations.next()) {
            (Some(operation), None) => operation,
            (None, None) => "move",
            _ => "transform",
        };
        let objects = crate::count::count(ids.len(), "object", "objects");
        self.edit(actor, &format!("{operation} {objects}"), |tx| {
            map_core::edit::transform(tx, &ids, transform)
        })?;
        Ok(transform.pivot)
    }

    pub fn materials(&self) -> &MaterialLibrary {
        &self.materials
    }

    pub fn compiling(&self) -> bool {
        self.compilation.busy(self.compiling)
    }

    pub fn launching(&self) -> bool {
        self.pending_view.strong_count() != 0
            || self
                .pending_launch
                .as_ref()
                .is_some_and(LaunchOrigin::active)
    }

    fn current_snapshot(&self, snapshot: &Snapshot) -> bool {
        snapshot.generation == self.document_generation
            && snapshot.revision == self.document.revision()
    }

    pub fn leak(&self) -> Option<&compiler::Leak> {
        self.leak
            .as_ref()
            .filter(|route| {
                self.current_snapshot(&route.snapshot)
                    && !self.instance_definitions_changed(route.instance_definitions)
            })
            .map(|route| &route.leak)
    }

    fn leak_of_job(&self, job: u64) -> Option<&compiler::Leak> {
        self.leak
            .as_ref()
            .filter(|route| route.job == job)
            .and_then(|_| self.leak())
    }

    pub fn game_running(&self) -> bool {
        self.game_run.as_ref().is_some_and(game::Run::running)
    }

    pub fn launch_readiness(&self) -> Result<&Path, String> {
        let path = self.compiled_launch_readiness()?;
        self.freeze_play_install()?;
        Ok(path)
    }

    fn compiled_launch_readiness(&self) -> Result<&Path, String> {
        self.ensure_partitions_resolved()?;
        self.ensure_entity_placement_resolved()?;
        self.ensure_entity_gallery_resolved()?;
        self.ensure_bulk_entities_resolved()?;
        if self.closing {
            return Err("the editor is closing".into());
        }
        if self.launching() || self.game_running() {
            return Err(
                "CS:S is already launching or running; close it before running another map".into(),
            );
        }
        if self.compiling() {
            return Err("wait for map compilation to finish".into());
        }
        let compiled = self
            .compiled
            .as_ref()
            .ok_or("compile the map before launching CS:S")?;
        if !self.current_snapshot(&compiled.snapshot) {
            return Err(
                "the map changed since compilation; compile it again before launching".into(),
            );
        }
        if let Some(error) = self.instance_dependency_issue(
            compiled.instance_dependencies.as_ref(),
            &compiled.instance_source_path,
            compiled.instance_definitions,
        ) {
            return Err(format!(
                "Instance source/dependencies changed since compilation; compile again before launching: {error}"
            ));
        }
        if compiled.instance_dependencies.is_some() && compiled.content_epoch != self.content_epoch
        {
            return Err(
                "Content changed since instance compilation; compile again before launching".into(),
            );
        }
        if let Some(error) = self.static_prop_source_issue(compiled.static_prop_sources.as_ref()) {
            return Err(format!("{error}; compile again before launching"));
        }
        if compiled.options.generate_reflections && compiled.content_epoch != self.content_epoch {
            return Err("Content or native runtime changed since reflection capture; compile again before launching".into());
        }
        if let Some(error) = baked_build::material_source_issue(
            compiled.material_sources.as_ref(),
            &compiler::Control::default(),
        ) {
            return Err(format!("{error}; compile again before launching"));
        }
        if compiled.options != self.compile_options() {
            return Err("Build settings changed since compilation; compile again or restore the previous settings before launching".into());
        }
        if let Some(claim) = &compiled.claim {
            claim.destination().verify().map_err(|error| {
                format!("Compiled output binding changed; compile again before launching: {error}")
            })?;
        }
        compiled
            .output_identity
            .as_ref()
            .map_err(|error| {
                format!(
                    "Compiled BSP identity is unavailable; compile again before launching: {error}"
                )
            })?
            .verify_metadata()
            .map_err(|error| {
                format!("Compiled BSP changed; compile again before launching: {error}")
            })?;
        if !compiled.path.is_file() {
            return Err("the compiled BSP is missing; compile the map again".into());
        }
        Ok(&compiled.path)
    }

    pub fn begin_launch(&mut self, actor: Actor) -> Result<LaunchRequest, String> {
        self.launch_readiness()?;
        self.begin_launch_frozen(actor, self.freeze_play_install(), None)
    }

    pub(crate) fn freeze_play_install(&self) -> Result<game::Install, String> {
        game::Install::from_game_with_root(&self.game, self.native_capture.engine_root())
    }

    pub(crate) fn begin_launch_frozen(
        &mut self,
        actor: Actor,
        install: Result<game::Install, String>,
        native: Option<crate::runtime::native_activity::Permit>,
    ) -> Result<LaunchRequest, String> {
        let bsp = self.compiled_launch_readiness()?.to_owned();
        let install = install?;
        install.verify()?;
        let mut native = match native {
            Some(permit) => Some(permit),
            None => self
                .native_activity
                .as_ref()
                .map(|client| {
                    client.reserve(
                        crate::runtime::native_activity::Phase::PlayStartup,
                        None,
                        Some(install.target()),
                    )
                })
                .transpose()?,
        };
        if let Some(permit) = &mut native {
            permit.phase(crate::runtime::native_activity::Phase::PlayStartup);
        }
        let static_prop_sources = self
            .compiled
            .as_ref()
            .and_then(|compiled| compiled.static_prop_sources.clone());
        let material_sources = self
            .compiled
            .as_ref()
            .and_then(|compiled| compiled.material_sources.clone());
        let mut origin = LaunchOrigin::new(self.document_generation);
        origin.static_props = static_prop_sources.is_some();
        origin.instances = self
            .compiled
            .as_ref()
            .is_some_and(|compiled| compiled.instance_dependencies.is_some());
        let request = LaunchRequest {
            native,
            path_claims: self.file_claims.authority(),
            artifact_claim: self
                .compiled
                .as_ref()
                .and_then(|compiled| compiled.claim.clone()),
            output_identity: self
                .compiled
                .as_ref()
                .ok_or("compile the map before launching CS:S")?
                .output_identity
                .as_ref()
                .map_err(|error| format!("Compiled BSP identity is unavailable: {error}"))?
                .clone(),
            origin,
            install,
            bsp,
            instance_dependencies: self
                .compiled
                .as_ref()
                .and_then(|compiled| compiled.instance_dependencies.clone()),
            static_prop_sources,
            material_sources,
        };
        self.launch_serial = self
            .launch_serial
            .checked_add(1)
            .expect("Launch serial exhausted");
        self.pending_launch = Some(request.origin());
        self.log(actor, "launching CS:S");
        Ok(request)
    }

    pub fn finish_launch(
        &mut self,
        actor: Actor,
        origin: &LaunchOrigin,
        result: Result<game::Run, String>,
    ) -> Result<game::Log, String> {
        let matching = self.pending_launch.as_ref().is_some_and(|pending| {
            pending.active() && Arc::ptr_eq(&pending.ticket, &origin.ticket)
        });
        if !matching {
            return self.reject_launch(
                result,
                "game launch result does not match the pending launch",
            );
        }
        self.pending_launch = None;
        if self.closing {
            return self.reject_launch(result, "the editor is closing");
        }
        if origin.generation != self.document_generation {
            let error =
                "game launch belongs to an earlier map; compile and launch the current map again";
            self.log(actor, error);
            return self.reject_launch(result, error);
        }
        if origin.cancelled() {
            let error = "game launch cancelled";
            self.log(actor, error);
            return self.reject_launch(result, error);
        }
        if origin.ticket.content_changed.load(Ordering::Acquire) {
            let error =
                "Content changed since static-prop compilation; compile again before launching";
            self.log(actor, error);
            return self.reject_launch(result, error);
        }
        match result {
            Ok(run) => {
                self.game_run = Some(run);
                self.game_exit_reported = false;
                self.log(actor, "launched CS:S; open Game Log for engine output");
                self.game_log(game::DEFAULT_LOG_LINES)
            }
            Err(error) => {
                self.log(actor, format!("game launch failed: {error}"));
                Err(error)
            }
        }
    }

    pub(crate) fn fail_launch_for_origin(
        &mut self,
        actor: Actor,
        origin: &LaunchOrigin,
        error: String,
    ) {
        if self
            .pending_launch
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(&pending.ticket, &origin.ticket))
        {
            self.pending_launch = None;
            origin.retire();
            self.log(actor, format!("game launch failed: {error}"));
        }
    }

    fn reject_launch(
        &mut self,
        result: Result<game::Run, String>,
        reason: &str,
    ) -> Result<game::Log, String> {
        if let Ok(run) = result
            && let Err(cleanup) = run.stop()
        {
            self.native_cleanup_error = Some(cleanup.clone());
            return Err(format!("{reason}; owned game cleanup failed: {cleanup}"));
        }
        Err(reason.into())
    }

    pub fn poll_game(&mut self) {
        if !self.game_exit_reported
            && let Some(run) = &self.game_run
            && !run.running()
        {
            let status = run.status();
            self.game_exit_reported = true;
            self.log(Actor::User, status.label());
        }
    }

    pub fn game_log(&mut self, lines: usize) -> Result<game::Log, String> {
        self.poll_game();
        let mut log = self
            .game_run
            .as_ref()
            .ok_or("no game has been launched by HammeRR")?
            .log(lines)?;
        log.native_activity = Some(self.native_activity_status());
        Ok(log)
    }

    pub fn stop_game(&mut self, actor: Actor) -> Result<(), String> {
        self.poll_game();
        let run = self
            .game_run
            .as_ref()
            .ok_or("no game has been launched by HammeRR")?;
        let was_running = run.running();
        run.stop()?;
        if !was_running {
            return Ok(());
        }
        self.game_exit_reported = true;
        self.log(actor, "stopped CS:S");
        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.commit_terminal_closing();
        if let Some(control) = self.pending_view.upgrade() {
            let _ = control.cancel();
        }
        self.detail_dictionary.clear();
        if let Some(origin) = &self.pending_launch {
            origin.cancel();
        }
        self.shutdown_definitions_load();
        self.shutdown_content_profile();
        self.shutdown_content_refresh();
        self.shutdown_recent_map();
        self.reset_instance_contents();
        self.reset_compiled_details();
        self.reset_baked_surfaces();
        self.shutdown_sky3d_preview();
        self.shutdown_rope_preview();
        self.shutdown_fog_preview();
        self.shutdown_instance_extraction();
        self.clear_external_comparison();
        self.clear_model_animation();
        self.clear_arrangement();
        self.clear_instance_collapse();
        self.shutdown_sound_preview();
        self.cancel_compile_on_shutdown();
        if let Some(run) = self.game_run.take()
            && let Err(error) = run.stop()
        {
            self.native_cleanup_error = Some(error);
        }
    }

    pub(crate) fn release_closed_claims(&mut self) {
        self.file_claims.source = None;
        if let Some(compiled) = &mut self.compiled {
            compiled.claim = None;
        }
        self.compilation.retained_pointfile = None;
    }

    pub(crate) fn instance_workers_busy(&self) -> bool {
        self.content_profile_worker_busy()
            || self.content_refresh_worker_busy()
            || self.recent_map_worker_busy()
            || self.content_workers_busy()
    }

    fn content_workers_busy(&self) -> bool {
        self.fog_preview_worker_busy()
            || self.baked_surfaces.worker.busy()
            || self.compiled_details.worker.busy()
            || self.instance_contents.worker.busy()
            || self.instance_extraction.worker.busy()
            || self.external_comparison.worker.busy()
            || self.geometry.arrangement.worker.busy()
            || self.geometry.instance_collapse.worker.busy()
            || self.sky3d_preview.worker.busy()
    }

    /// The nearest visible object along a ray. Brushes made only of tool
    /// materials can't be picked while tool textures are hidden.
    pub fn pick(&mut self, ray: &Ray) -> Option<Hit> {
        self.pick_with_rope_preview(ray, None)
    }

    pub fn pick_with_rope_preview(&mut self, ray: &Ray, rope_preview: Option<bool>) -> Option<Hit> {
        self.pick_with_previews(ray, rope_preview, None)
    }

    pub fn pick_with_previews(
        &mut self,
        ray: &Ray,
        rope_preview: Option<bool>,
        instance_contents: Option<bool>,
    ) -> Option<Hit> {
        let mut view = self.view;
        if let Some(rope_preview) = rope_preview {
            view.rope_preview = rope_preview;
        }
        if let Some(instance_contents) = instance_contents {
            view.instance_contents = instance_contents;
        }
        self.pick_filtered_with_previews(ray, view, false)
    }

    pub fn pick_for_selection(&mut self, ray: &Ray) -> Option<Hit> {
        self.pick_filtered_with_previews(ray, self.view, true)
    }

    pub fn view_far_z(&self, camera: &Camera) -> Result<Option<f32>, String> {
        let fog = self.fog_render_state_for_view(camera, self.view.surface, Default::default())?;
        Ok(render::fog::far_z(fog.fog, camera))
    }

    pub fn pick_for_view(
        &mut self,
        ray: &Ray,
        camera: &Camera,
        view: ViewOptions,
        overrides: fog::Overrides,
        selection_only: bool,
    ) -> Result<Option<Hit>, String> {
        let display = self.resolve_scene_display_for_render(view, camera)?;
        let fog = self.fog_render_state_for_render(view, camera, overrides, display)?;
        let far_z = render::fog::far_z(fog.fog, camera);
        let clipped = camera.clip_pick_ray(*ray)?;
        Ok(self
            .pick_filtered_with_previews(&clipped, view, selection_only)
            .filter(|hit| camera.within_far_plane(hit.point, far_z))
            .map(|mut hit| {
                hit.distance += clipped.origin.distance(ray.origin);
                hit
            }))
    }

    fn pick_filtered_with_previews(
        &mut self,
        ray: &Ray,
        view: ViewOptions,
        selection_only: bool,
    ) -> Option<Hit> {
        let references = self.instance_contents_hits(ray, view);
        let hidden = self.hidden_brushes_for_view(true, view);
        let document = self.render_document();
        let filters = self.selection_filters();
        let solids = selection_only
            .then(|| filters.allowed_solids(document))
            .flatten();
        if self.face_mode {
            query::pick_face(document, ray, |s| !hidden.contains(&s.id))
        } else {
            let evaluation = self.working_evaluation(document);
            let models = &evaluation.models;
            let posed = self.posed_preview_models(document, view, &evaluation);
            let ids = models
                .instances
                .iter()
                .filter(|instance| instance.has_geometry())
                .map(|instance| instance.id)
                .collect::<HashSet<_>>();
            let ordinary = query::pick_with_entity_filter(
                document,
                ray,
                references.terrain.as_deref(),
                |solid| {
                    !hidden.contains(&solid.id)
                        && solids.as_ref().is_none_or(|ids| ids.contains(&solid.id))
                },
                |entity| {
                    (!selection_only || filters.allows(document, ObjectId::Entity(entity.id)))
                        && !ids.contains(&ObjectId::Entity(entity.id))
                        && !evaluation
                            .helpers
                            .get(&ObjectId::Entity(entity.id))
                            .is_some_and(|helper| helper.local_bounds.is_some())
                        && evaluation.objects.contains(&ObjectId::Entity(entity.id))
                },
            );
            ordinary
                .into_iter()
                .chain(self.pick_fgd_helpers(document, &evaluation, ray))
                .chain(
                    models
                        .instances
                        .iter()
                        .filter(|instance| evaluation.objects.contains(&instance.id))
                        .filter_map(|instance| {
                            posed.get(&instance.id).unwrap_or(instance).pick(ray)
                        }),
                )
                .chain(
                    view.rope_preview
                        .then(|| self.rope_preview_geometry_in(document, view.instance_contents))
                        .into_iter()
                        .flat_map(|preview| {
                            preview
                                .links
                                .iter()
                                .filter_map(|link| link.pick(ray))
                                .collect::<Vec<_>>()
                        }),
                )
                .chain(references.hits)
                .filter(|hit| !selection_only || filters.allows(document, hit.object))
                .min_by(|a, b| {
                    a.distance
                        .total_cmp(&b.distance)
                        .then(a.object.cmp(&b.object))
                })
                .map(|mut hit| {
                    if selection_only {
                        hit.object = self.object_selection_mode().hit_object(hit);
                    }
                    hit
                })
        }
    }

    fn hidden_tool_brushes(&mut self) -> HashSet<u32> {
        self.hidden_brushes_for(true)
    }

    fn hidden_brushes_for(&mut self, render: bool) -> HashSet<u32> {
        self.hidden_brushes_for_view(render, self.view)
    }

    fn hidden_brushes_for_view(&mut self, render: bool, view: ViewOptions) -> HashSet<u32> {
        let document = if render {
            self.model_browser
                .document(self)
                .unwrap_or(self.geometry.document(&self.document))
        } else {
            &self.document
        };
        let mut hidden = HashSet::new();
        if !view.tool_textures {
            let (materials, game) = (&mut self.materials, &self.game);
            for solid in document.vmf().solids() {
                let all_tools = materials.all_tools(game, solid.sides.iter());
                if all_tools {
                    hidden.insert(solid.id);
                }
            }
        }
        if self.display_visibility_filtered() {
            let document = if render {
                self.model_browser
                    .document(self)
                    .unwrap_or(self.geometry.document(&self.document))
            } else {
                &self.document
            };
            let evaluation = self.working_evaluation(document);
            hidden.extend(
                document
                    .vmf()
                    .solids()
                    .filter(|solid| !evaluation.solids.contains(&solid.id))
                    .map(|solid| solid.id),
            );
        }
        hidden
    }

    pub fn render_document(&self) -> &Document {
        self.model_browser.document(self).unwrap_or_else(|| {
            let document = self.geometry.document(&self.document);
            if self
                .geometry
                .face_preview
                .as_ref()
                .is_some_and(|preview| std::ptr::eq(document, &preview.document))
                && self.face_terrain_context_error().is_some()
            {
                &self.document
            } else {
                document
            }
        })
    }

    pub fn build_scene(&mut self) -> SceneMesh {
        self.build_scene_for_view(self.view())
    }

    pub fn build_scene_for_view(&mut self, view: ViewOptions) -> SceneMesh {
        self.build_scene_for_camera(view, &self.camera())
    }

    pub fn build_scene_for_camera(&mut self, view: ViewOptions, camera: &Camera) -> SceneMesh {
        self.build_scene_with_baked_surfaces(view, camera, true)
    }

    fn instance_contents_scene_failure(
        &mut self,
        view: ViewOptions,
        mut report: serde_json::Value,
        error: String,
    ) -> SceneMesh {
        report["displayed"] = serde_json::json!(false);
        report["status"] = serde_json::json!("failed");
        report["summary"] = serde_json::json!(format!(
            "Instance contents unavailable: {error}; ordinary scene retained"
        ));
        report["error"] = serde_json::json!(error);
        let ordinary = self.build_scene_for_view(ViewOptions {
            instance_contents: false,
            ..view
        });
        self.retain_instance_contents_render_report(report);
        ordinary
    }

    fn build_scene_with_baked_surfaces(
        &mut self,
        view: ViewOptions,
        camera: &Camera,
        allow_baked_surfaces: bool,
    ) -> SceneMesh {
        self.preflight_carve_preview();
        self.preflight_terrain_removal_preview();
        self.preflight_face_terrain_context();
        self.preflight_rope_placement();
        self.preflight_rope_preview();
        self.preflight_compiled_visibility();
        self.preflight_compiled_details();
        self.preflight_baked_surfaces();
        self.preflight_compiled_prop_leaf_bounds();
        let sky3d = self.sky3d_preview_scene();
        let skybox = (view.sky_preview && view.surface == render::SurfaceView::Textured)
            .then(|| self.skybox_preview_for(view))
            .flatten();
        let (selected, selected_faces) = self.displayed_selection();
        let overlays = self.partition_face_overlays();
        let mut references = self.instance_contents_preview(view, camera, &selected);
        for (instance, source) in references.models.iter_mut().zip(&references.model_sources) {
            instance.draw_surface = view.authored_models
                && !self.baked_static_prop_replaces(|origin| source.matches(origin));
        }
        let mut layer = references
            .mesh
            .as_deref()
            .map(|mesh| render::references::Layer {
                mesh,
                brushes: mesh
                    .brushes
                    .iter()
                    .filter(|brush| references.owners.contains(&brush.owner))
                    .collect(),
                remaining: references.remaining,
                overlays: mesh
                    .overlays
                    .iter()
                    .filter(|overlay| references.owners.contains(&overlay.owner))
                    .collect(),
                points: Vec::new(),
                brush_targets: references.visible_brush_targets().collect(),
            });
        let document = self
            .model_browser
            .document(self)
            .unwrap_or(self.geometry.document(&self.document));
        let evaluation = self.working_evaluation(document);
        let particle_preview =
            self.prepare_model_and_particle_preview(document, view, &evaluation, |id| {
                selected.contains(&id)
            });
        let icons = self.fgd_icon_instances(
            document,
            &evaluation,
            view.entity_images,
            view.sprite_resources,
            view.additive_sprite_guides,
        );
        if let Some(layer) = &mut layer {
            let displayed = icons
                .values()
                .filter(|icon| icon.asset.material.is_some())
                .count();
            layer.points = references.point_helpers(self, view, displayed);
        }
        let model_guides = self.fgd_model_guides(
            document,
            &evaluation,
            view.entity_model_guides,
            layer
                .as_mut()
                .map(|layer| layer.points.as_mut_slice())
                .unwrap_or_default(),
        );
        let mut lighting =
            lighting_preview::prepare(self, document.vmf(), &evaluation.objects, view, &references);
        let baked_surfaces = allow_baked_surfaces && self.baked_surfaces_visible();
        let posed_models = particle_preview.as_ref().ok().map(|plan| &plan.models);
        let root_models = (baked_surfaces
            || !view.authored_models
            || posed_models.is_some_and(|poses| !poses.is_empty()))
        .then(|| {
            let mut models = evaluation.models.instances.clone();
            for instance in &mut models {
                if let Some(posed) = posed_models.and_then(|poses| poses.get(&instance.id)) {
                    *instance = posed.clone();
                }
                instance.draw_surface = view.authored_models
                    && !self.baked_static_prop_replaces(|origin| {
                        matches!(origin, compiler::entity_origins::Origin::Root { entity }
                        if instance.id == map_core::ObjectId::Entity(*entity))
                    });
            }
            models
        });
        let empty_terrain_normals = BTreeMap::new();
        let parent_terrain_normals = if baked_surfaces {
            &empty_terrain_normals
        } else {
            references.terrain_normals.as_ref()
        };
        let projected_overlays = (!baked_surfaces && view.surface == render::SurfaceView::Textured)
            .then(|| render::scene::OverlayPreview {
                draft: self.overlay_render_draft(),
            });
        let textured = view.surface == render::SurfaceView::Textured;
        let mut mesh = match SceneMesh::try_build_with_reference_terrain_filtered(
            document.vmf(),
            &self.game,
            &mut self.materials,
            (&selected, &selected_faces),
            &overlays,
            (
                root_models
                    .as_deref()
                    .unwrap_or(&evaluation.models.instances),
                &evaluation.helpers,
            ),
            (&icons, &model_guides),
            skybox,
            view.tool_textures,
            view.selection_tint,
            view.normal_maps && textured,
            view.lighting_preview && textured,
            textured.then_some(view.fx_shape),
            &references.models,
            layer.as_ref(),
            !baked_surfaces,
            view.entity_helpers,
            parent_terrain_normals,
            projected_overlays,
            |id| evaluation.objects.contains(&id),
        ) {
            Ok(mesh) => mesh,
            Err(error) => {
                return self.instance_contents_scene_failure(view, references.report, error);
            }
        };
        let mut rope_error = None;
        let preview = self.rope_preview_geometry_in(document, references.mesh.is_some());
        if let Some(appearance) = self.rope_preview_appearance()
            && let Err(error) =
                mesh.append_rope_preview(&preview, &appearance, &selected, view.selection_tint)
        {
            rope_error = Some(error);
        }
        let rope_placement_error = self.append_rope_placement_preview(&mut mesh).err();
        mesh.normal_maps.requested = view.normal_maps;
        mesh.sky3d = sky3d;
        lighting.report.admitted_receivers = mesh.lighting.report.admitted_receivers;
        lighting.report.excluded_receivers = mesh.lighting.report.excluded_receivers;
        lighting.report.terrain = mesh.lighting.report.terrain;
        lighting.report.models = mesh.lighting.report.models;
        for diagnostic in mesh.lighting.report.diagnostics {
            lighting.report.diagnostic(
                diagnostic.entity,
                diagnostic.material.as_deref(),
                &diagnostic.reason,
            );
        }
        lighting.report.diagnostics_truncated |= mesh.lighting.report.diagnostics_truncated;
        if !lighting.report.active {
            lighting.report.excluded_receivers += lighting.report.admitted_receivers;
            lighting.report.admitted_receivers = 0;
            lighting.report.terrain.exclude_admitted();
            lighting.report.models.exclude_admitted();
            for vertex in mesh
                .vertices
                .iter_mut()
                .filter(|vertex| vertex.lighting_receiver == 1)
            {
                vertex.lighting_receiver = 0;
            }
        }
        lighting.report.source = Some(render::lighting::Source {
            document_generation: self.document_generation,
            revision: self.document.revision(),
            render_revision: self.render_document().revision(),
            scene_serial: self.scene_serial,
            working_region_stamp: self.working_region_stamp(),
            material_generation: self.materials.generation(),
        });
        mesh.lighting = lighting;
        mesh.prepare_lighting(&self.materials, view.lighting_quality);
        if let Some(mut layer) = layer {
            layer
                .brushes
                .retain(|brush| self.instance_brush_interactive(brush, view));
            let appended = if baked_surfaces || textured {
                mesh.append_reference_outlines(&layer, &selected)
            } else {
                mesh.append_references(&layer, &mut self.materials, &self.game, &selected, view)
            };
            if let Err(error) = appended {
                drop(mesh);
                return self.instance_contents_scene_failure(view, references.report, error);
            }
        }
        self.retain_instance_contents_render_report(references.report);
        if let Some(points) = self.pointfile_points() {
            mesh.set_leak_path(points);
        }
        if view.entity_helpers {
            self.append_fgd_sphere_guides(&mut mesh);
            self.append_fgd_line_guides(&mut mesh);
            self.append_fgd_static_guides(&mut mesh);
            self.append_source_projector_guides(&mut mesh);
            self.append_fgd_frustum_guides(&mut mesh);
        }
        if !view.authored_models {
            for instance in references
                .models
                .iter()
                .filter(|instance| instance.has_geometry())
            {
                let (low, high) = instance.bounds();
                mesh.add_bounds_lines(low, high, [130, 155, 180, 255]);
            }
        }
        self.append_presentation_guides(&mut mesh, view);
        self.append_context_guides(&mut mesh);
        self.append_measurement_guides(&mut mesh);
        self.append_linked_path_guides(&mut mesh);
        self.append_model_attachment_guide(&mut mesh);
        self.append_surface_placement_guide(&mut mesh);
        self.append_magnetic_snapping_guide(&mut mesh);
        self.append_entity_placement_guide(&mut mesh);
        self.append_entity_gallery_guides(&mut mesh);
        self.append_volume_guide(&mut mesh);
        self.append_compile_region_guide(&mut mesh);
        self.append_compiled_visibility_guide(&mut mesh);
        self.append_compiled_details(&mut mesh);
        if baked_surfaces
            && self
                .append_baked_surfaces(&mut mesh, view.authored_models)
                .is_err()
        {
            drop(mesh);
            return self.build_scene_with_baked_surfaces(view, camera, false);
        }
        self.append_compiled_prop_leaf_bounds(&mut mesh);
        self.append_overlay_guide(&mut mesh);
        self.append_component_guides(&mut mesh);
        self.append_terrain_triangle_guides(&mut mesh);
        self.append_clip_points(&mut mesh);
        self.append_polygon_outline(&mut mesh);
        self.append_reference_images(&mut mesh);
        if let Some(error) = rope_error {
            self.fail_rope_preview_render(error);
        }
        if let Some(error) = rope_placement_error {
            self.fail_rope_placement_render(error);
        }
        self.append_carve_preview_diagnostic(&mut mesh);
        self.append_terrain_removal_diagnostic(&mut mesh);
        self.append_face_terrain_context_diagnostic(&mut mesh);
        self.append_particle_preview(
            &mut mesh,
            particle_preview,
            allow_baked_surfaces,
            view.particle_time,
        );
        mesh
    }

    /// Material names (as used in maps) containing `query`, case-insensitive.
    pub fn search_materials(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        let query = query.to_ascii_lowercase();
        Ok(self
            .game
            .list("materials", ".vmt")
            .map_err(|error| format!("Material catalog: {error}"))?
            .into_iter()
            .filter_map(|p| {
                Some(
                    p.strip_prefix("materials/")?
                        .strip_suffix(".vmt")?
                        .to_owned(),
                )
            })
            .filter(|name| name.contains(&query))
            .take(limit)
            .collect())
    }
}
