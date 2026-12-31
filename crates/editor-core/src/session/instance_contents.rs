use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::Arc;

use compiler::instances::{self, DependencyGuard, InstanceStats, SourceLocation};
use glam::DVec3;
use map_core::query::{Hit, Ray, SurfaceHit};
use map_core::surface::FaceId;
use map_core::{BrushGeometry, Document, ObjectId};
use render::references::{self, Brush, Face, Mesh, Surface};
use render::scene::{LineVertex, PoolShape, SolidOwner, TerrainNormalOverride, Vertex};
use serde_json::{Value, json};
use source_formats::vmf::{Vmf, parse_vec3};

use super::instance_reference::is_reference;
use super::placement::Triggers;
use super::worker::{Slot, Ticket};
use super::{Actor, Session};

mod edit;
mod lights;
mod models;
mod overlays;
mod ropes;
mod terrain;

pub use edit::ChildChange;
pub(super) use ropes::RopeInstances;

pub const BRUSH_MODEL_PREVIEW_REASON: &str = "Refresh resolves child brush pivots and authored poses from the saved solids and mounted materials. Picking and framing use the posed bodies. Origin brushes and invisible water volumes have no reference geometry.";
pub const PROP_PREVIEW_REASON: &str = "Enable Instance contents to load prop models. Runtime props show their authored pose. Use Reload models after asset changes.";
pub const ENVIRONMENT_LIGHT_PREVIEW_REASON: &str = "Enable Instance contents to see light markers. Select the reference to show spotlight cones and sun direction. Map lights in Textured view shares the parent's light and sun limits.";
pub const FOG_PREVIEW_REASON: &str = "Child fog markers select and frame with their outer reference. Child controllers cannot drive the parent's Fog preview.";
pub const LIGHTING_ORIGIN_PREVIEW_REASON: &str =
    "Lighting-origin markers select and frame with their outer reference.";
pub const SPOTLIGHT_TARGET_PREVIEW_REASON: &str = "Spotlights aim at their transformed targets. Target markers select and frame with their outer reference.";
pub const PLAYER_SPAWN_PREVIEW_REASON: &str = "Spawn markers select and frame with their outer reference. Enable Guide models to show player models declared in the FGD.";
pub const VISCLUSTER_PREVIEW_REASON: &str = "Visibility cluster brushes select and frame with their outer reference. Enable Tool textures for tool faces. Compile to resolve visibility groups.";
pub const OCCLUDER_PREVIEW_REASON: &str = "Occluder brushes select and frame with their outer reference. Enable Tool textures for tool faces. Compile to resolve occluder polygons.";
pub const OVERLAY_PREVIEW_REASON: &str = "Enable Instance contents in Textured view to project supported child overlays onto their bound world, detail and terrain faces. Overlay helpers add no icons, picking or framing bounds. Edit projections in the child.";
pub const CUBEMAP_PREVIEW_REASON: &str =
    "Cubemap sample markers select and frame with their outer reference.";

const SPRITE_PREVIEW_REASON: &str = "Turn on Sprites. Use a centered sprite with zero final angles and an env_sprite FGD. Select the image to pick the reference.";

pub const HELPER_PREVIEWS: [(&str, &str, &str, &str); 10] = [
    (
        "runtime_entities",
        "Runtime entities",
        "runtime_entity_preview",
        "Show authored point helpers and models with Instance contents. Enable Instance contents before choosing Prepare preview in Rope preview. Pick and frame the outer reference. Runtime inputs and parent motion are not simulated.",
    ),
    (
        "lighting_origins",
        "Lighting origins",
        "lighting_origin_preview",
        LIGHTING_ORIGIN_PREVIEW_REASON,
    ),
    (
        "spotlight_targets",
        "Spotlight targets",
        "spotlight_target_preview",
        SPOTLIGHT_TARGET_PREVIEW_REASON,
    ),
    (
        "player_spawns",
        "Player spawns",
        "player_spawn_preview",
        PLAYER_SPAWN_PREVIEW_REASON,
    ),
    (
        "sprites",
        "Sprites",
        "sprite_preview",
        SPRITE_PREVIEW_REASON,
    ),
    (
        "areaportals",
        "Area portals",
        "areaportal_preview",
        "Enable Tool textures to see the portal brushes. Compile to check area boundaries.",
    ),
    (
        "visclusters",
        "Visibility clusters",
        "viscluster_preview",
        VISCLUSTER_PREVIEW_REASON,
    ),
    (
        "occluders",
        "Occluders",
        "occluder_preview",
        OCCLUDER_PREVIEW_REASON,
    ),
    (
        "overlays",
        "Overlays",
        "overlay_preview",
        OVERLAY_PREVIEW_REASON,
    ),
    (
        "cubemaps",
        "Cubemap samples",
        "cubemap_preview",
        CUBEMAP_PREVIEW_REASON,
    ),
];

const MAX_DIAGNOSTICS: usize = 64;
const MAX_ROWS: usize = 64;
// Includes bounded dependency paths, source stamps and retained reports.
const AUXILIARY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct Key {
    generation: u64,
    revision: u64,
    path: Option<PathBuf>,
    brush_texture_shadows: bool,
    definitions_serial: u64,
}

impl Key {
    fn capture(session: &Session) -> Self {
        Self {
            generation: session.document_generation,
            revision: session.document.revision(),
            path: session.path.clone(),
            brush_texture_shadows: session.compile_options().brush_texture_shadows,
            definitions_serial: session.definitions_serial(),
        }
    }

    fn current(&self, session: &Session) -> bool {
        self.generation == session.document_generation
            && self.revision == session.document.revision()
            && self.path == session.path
            && self.definitions_serial == session.definitions_serial()
    }

    fn json(&self) -> Value {
        json!({"generation":self.generation,"revision":self.revision,"path":self.path.as_ref().map(|path|bounded(&path.to_string_lossy()))})
    }
}

struct Pending {
    token: u64,
    edit_owner: Option<Actor>,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) worker: Slot,
    serial: u64,
    render_serial: u64,
    pending: Option<Pending>,
    ready: Option<Arc<Ready>>,
    preview: Option<Arc<edit::Preview>>,
    status: &'static str,
    error: Option<String>,
    rendered_report: Value,
    presentation_key: Option<(Option<&'static str>, Vec<u32>)>,
    models: std::cell::RefCell<Option<Arc<models::Cached>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PlacementGuard {
    token: Option<u64>,
    enabled: bool,
    tool_textures: bool,
    model_epoch: u64,
    content_epoch: u64,
}

pub struct Request {
    token: u64,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
    vmf: Option<Vmf>,
    location: Option<SourceLocation>,
    game: Arc<source_formats::gamefs::GameFs>,
    definitions: Arc<source_formats::fgd::Catalog>,
    edit: Option<edit::Proposal>,
    worker: Ticket,
}

pub struct RefreshResult {
    token: u64,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
    result: Result<Ready, String>,
    _worker: Ticket,
}

#[derive(Clone, Copy)]
pub struct RenderGuard {
    serial: u64,
    enabled: bool,
}

struct Owner {
    id: u32,
    file: String,
    origin: DVec3,
    angles: DVec3,
    bounds: Option<[DVec3; 2]>,
    world_brushes: usize,
    detail_brushes: usize,
    brush_models: usize,
    model_brushes: usize,
    visibility_brushes: usize,
    point_helpers: usize,
}

impl Owner {
    fn include(&mut self, bounds: [DVec3; 2]) {
        self.bounds = Some(
            self.bounds
                .map_or(bounds, |old| [old[0].min(bounds[0]), old[1].max(bounds[1])]),
        );
    }

    fn json(&self) -> Value {
        json!({"owner":format!("entity:{}",self.id),"file":self.file,"origin":self.origin.to_array(),"angles":self.angles.to_array(),"bounds":self.bounds.map(|bounds|bounds.map(|point|point.to_array())),"world_brushes":self.world_brushes,"detail_brushes":self.detail_brushes,"brush_models":self.brush_models,"model_brushes":self.model_brushes})
    }
}

struct BrushRecord {
    bounds: [DVec3; 2],
    file: String,
    child: u32,
    child_entity: Option<u32>,
}

impl BrushRecord {
    fn provenance(&self, brush: &Brush) -> Value {
        let owner = brush.owner;
        let mut row =
            json!({"owner":format!("entity:{owner}"),"file":self.file,"child_brush":self.child});
        if let Some(entity) = self.child_entity {
            row["child_entity"] = entity.into();
        }
        if let SolidOwner::VisibilityHelper(class) = brush.kind {
            row["visibility_helper"] = class.into();
        }
        row
    }
}

fn face_json(face: &Face, brush: &Brush, record: &BrushRecord) -> Value {
    let mut row = record.provenance(brush);
    row["child_side"] = face.original_side.into();
    row["triangles"] = (face.indices.len() / 3).into();
    if let Surface::Terrain(patch) = &face.surface {
        row["terrain"] = true.into();
        row["power"] = (patch.mesh.size - 1).ilog2().into();
        row["vertices"] = patch.mesh.positions.len().into();
    }
    row
}

struct Ready {
    mesh: Arc<Mesh>,
    terrain_normals: Arc<BTreeMap<FaceId, TerrainNormalOverride>>,
    key: Key,
    owners: Vec<Owner>,
    brushes: Vec<BrushRecord>,
    dependencies: Option<DependencyGuard>,
    edit: Option<edit::Preview>,
    stats: InstanceStats,
    diagnostics: Vec<Value>,
    diagnostics_truncated: bool,
    cpu_bytes: usize,
    gpu_bytes: usize,
    points: Arc<[lights::Source]>,
    point_budget: lights::Budget,
    control: compiler::Control,
}

impl Ready {
    fn verify(&self, session: &Session) -> Result<(), String> {
        if !self.key.current(session) {
            return Err("Map, referring path or entity definitions changed. Load contents".into());
        }
        if self
            .dependencies
            .as_ref()
            .is_some_and(DependencyGuard::tracks_materials)
            && self.key.brush_texture_shadows != session.compile_options().brush_texture_shadows
        {
            return Err("Brush texture shadows changed. Load contents".into());
        }
        if let Some(guard) = &self.dependencies {
            guard
                .verify_metadata()
                .map_err(|error| bounded(&error.to_string()))?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct InstanceHits {
    pub hits: Vec<Hit>,
    pub terrain: Option<Arc<BTreeMap<FaceId, TerrainNormalOverride>>>,
}

pub struct Presentation {
    pub(crate) remaining: references::MeshBudget,
    pub mesh: Option<Arc<Mesh>>,
    pub terrain_normals: Arc<BTreeMap<FaceId, TerrainNormalOverride>>,
    pub owners: BTreeSet<u32>,
    pub report: Value,
    pub models: Vec<render::models::Instance>,
    pub(in crate::session) model_sources: Vec<models::ModelSource>,
    points: Arc<[lights::Source]>,
}

fn face_intersection(face: &Face, ray: &Ray) -> Option<(f64, DVec3)> {
    match &face.surface {
        Surface::Polygon(points) => points[1..]
            .windows(2)
            .find_map(|edge| map_core::query::ray_triangle(ray, [points[0], edge[0], edge[1]]))
            .map(|distance| (distance, face.normal)),
        Surface::Terrain(terrain) => terrain
            .triangles
            .iter()
            .filter_map(|triangle| {
                let [a, b, c] = triangle.map(|i| terrain.mesh.positions[i]);
                let distance = map_core::query::ray_triangle(ray, [a, b, c])?;
                let normal = (c - a).cross(b - a).try_normalize()?;
                Some((distance, normal))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0)),
    }
}

fn bounded(value: &str) -> String {
    map_core::entity_helpers::bounded_preview(value, instances::MAX_FIELD_BYTES)
}

fn limits() -> Value {
    json!({"instances":instances::MAX_INSTANCES,"files":instances::MAX_FILES,"file_bytes":instances::MAX_FILE_BYTES,"total_bytes":instances::MAX_TOTAL_BYTES,"file_nodes":instances::MAX_FILE_NODES,"total_nodes":instances::MAX_TOTAL_NODES,"depth":instances::MAX_DEPTH,"expansion_depth":instances::MAX_EXPANSION_DEPTH,"objects":instances::MAX_OBJECTS,"sides":instances::MAX_SIDES,"sides_per_brush":instances::MAX_BRUSH_SIDES,"geometry_work":instances::MAX_GEOMETRY_WORK,"terrain_source_vertices":instances::MAX_TERRAIN_SOURCE_VERTICES,"terrain_expanded_vertices":instances::MAX_TERRAIN_EXPANDED_VERTICES,"terrain_grid_work":instances::MAX_TERRAIN_GRID_WORK,"terrain_context_vertices":references::MAX_VERTICES,"terrain_parent_lod":"must_match_ordinary_context","lighting_origin_name_bytes":instances::MAX_LIGHTING_ORIGIN_NAME_BYTES,"spotlight_target_name_bytes":instances::MAX_LIGHTING_ORIGIN_NAME_BYTES,"field_bytes":instances::MAX_FIELD_BYTES,"parent_bytes":instances::MAX_PARENT_BYTES,"vertices":references::MAX_VERTICES,"indices":references::MAX_INDICES,"line_vertices":references::MAX_LINES,"pick_triangles":references::MAX_TRIANGLES,"cpu_bytes":references::MAX_CPU_BYTES,"gpu_bytes":references::MAX_GPU_BYTES,"model_scene_vertices":render::models::MAX_SCENE_VERTICES,"model_scene_indices":render::models::MAX_SCENE_INDICES,"rows":MAX_ROWS,"diagnostics":MAX_DIAGNOSTICS,"active_workers":1,"cached_snapshots":1})
}

fn count_bytes(vertices: usize, indices: usize, edges: usize) -> Option<usize> {
    vertices
        .checked_mul(size_of::<Vertex>())?
        .checked_add(indices.checked_mul(size_of::<u32>())?)?
        .checked_add(edges.checked_mul(size_of::<LineVertex>())?)
}

fn reserve<T>(values: &mut Vec<T>, additional: usize, maximum: usize) -> Result<(), String> {
    let needed = values
        .len()
        .checked_add(additional)
        .ok_or("Instance capacity overflow")?;
    if needed > maximum {
        return Err("Instance capacity exceeds its geometry limit".into());
    }
    if needed > values.capacity() {
        let target = needed
            .checked_next_power_of_two()
            .unwrap_or(maximum)
            .min(maximum);
        values
            .try_reserve_exact(target - values.len())
            .map_err(|error| error.to_string())?;
    }
    if values.capacity() > maximum {
        return Err("Instance retained capacity exceeds its geometry limit".into());
    }
    Ok(())
}

fn allocation(
    mesh: &Mesh,
    records: &[BrushRecord],
    records_capacity: usize,
    owners: &[Owner],
    owners_capacity: usize,
) -> Option<usize> {
    count_bytes(
        mesh.vertices.capacity(),
        mesh.indices.capacity(),
        mesh.edges.capacity(),
    )?
    .checked_add(mesh.brushes.capacity().checked_mul(size_of::<Brush>())?)?
    .checked_add(records_capacity.checked_mul(size_of::<BrushRecord>())?)?
    .checked_add(records.iter().try_fold(0usize, |bytes, record| {
        bytes.checked_add(record.file.capacity())
    })?)?
    .checked_add(owners_capacity.checked_mul(size_of::<Owner>())?)?
    .checked_add(
        owners
            .iter()
            .map(|owner| owner.file.capacity())
            .sum::<usize>(),
    )?
    .checked_add(AUXILIARY_BYTES)
}

impl Request {
    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn run(self) -> RefreshResult {
        self.run_with(Self::prepare)
    }

    fn run_with(self, prepare: impl FnOnce(&Self) -> Result<Ready, String>) -> RefreshResult {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| prepare(&self)))
            .unwrap_or_else(|_| Err("Instance contents worker panicked".into()));
        RefreshResult {
            token: self.token,
            identity: self.identity,
            control: self.control,
            key: self.key,
            result,
            _worker: self.worker,
        }
    }

    fn prepare(&self) -> Result<Ready, String> {
        self.control.checkpoint()?;
        let Some(vmf) = self.vmf.as_ref() else {
            return Ok(Ready {
                mesh: Arc::new(Mesh::default()),
                terrain_normals: Arc::default(),
                key: self.key.clone(),
                owners: Vec::new(),
                brushes: Vec::new(),
                dependencies: None,
                edit: None,
                stats: InstanceStats::default(),
                diagnostics: Vec::new(),
                diagnostics_truncated: false,
                cpu_bytes: 0,
                gpu_bytes: 0,
                points: Arc::default(),
                point_budget: lights::Budget::default(),
                control: self.control.clone(),
            });
        };
        let mut report = compiler::Report::default();
        let materials = instances::PreviewMaterials {
            game: &self.game,
            brush_texture_shadows: self.key.brush_texture_shadows,
        };
        let (prepared, edit) = if let Some(proposal) = &self.edit {
            let edit = proposal.prepare(&self.control)?;
            let prepared = proposal.guard.preview_child(
                vmf,
                &edit.file,
                &edit.text,
                materials,
                &self.control,
                &mut report,
            )?;
            (prepared, Some(edit))
        } else {
            let source = self
                .location
                .clone()
                .map(|location| location.hydrate(&self.control))
                .transpose()
                .map_err(|error| bounded(&error.to_string()))?;
            let prepared = instances::resolve_for_preview(
                vmf,
                source.as_ref(),
                materials,
                &self.control,
                &mut report,
            )
            .map_err(|error| bounded(&error.message))?;
            (prepared, None)
        };
        let mut owners = vmf
            .entities
            .iter()
            .filter(|entity| !entity.hidden && is_reference(entity))
            .map(|entity| {
                Ok(Owner {
                    id: entity.id,
                    file: instances::filename(entity.properties.get("file").unwrap_or_default())?,
                    origin: entity.origin().unwrap_or(DVec3::ZERO),
                    angles: entity
                        .properties
                        .get("angles")
                        .and_then(parse_vec3)
                        .unwrap_or(DVec3::ZERO),
                    bounds: None,
                    world_brushes: 0,
                    detail_brushes: 0,
                    brush_models: 0,
                    model_brushes: 0,
                    visibility_brushes: 0,
                    point_helpers: 0,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (points, point_budget, mut source_bytes) =
            lights::sources(&prepared, &self.control, &self.definitions, &mut owners)?;
        let brush_targets = lights::brush_targets(&prepared, &self.control, &mut source_bytes)?;
        let (overlays, source_bytes) = overlays::sources(&prepared, &self.control, source_bytes)?;
        let source_bytes = if prepared
            .dependencies()
            .is_some_and(DependencyGuard::tracks_materials)
        {
            source_bytes
                .checked_add(instances::MAX_PREVIEW_MATERIAL_METADATA)
                .ok_or("Instance material source size overflow")?
        } else {
            source_bytes
        };
        let owner_bytes = owners
            .capacity()
            .checked_mul(size_of::<Owner>())
            .and_then(|bytes| {
                owners.iter().try_fold(bytes, |bytes, owner| {
                    bytes.checked_add(owner.file.capacity())
                })
            })
            .and_then(|bytes| bytes.checked_add(source_bytes))
            .ok_or("Instance owner CPU size overflow")?;
        let terrain::Prepared {
            mut surfaces,
            parent_normals,
        } = terrain::prepare(&prepared, vmf, &self.control, &mut report)?;
        let terrain_normals = Arc::new(parent_normals);
        let terrain_normals_bytes =
            terrain::normal_bytes(&terrain_normals).ok_or("Instance terrain CPU size overflow")?;
        if surfaces
            .values()
            .map(terrain::Surface::bytes)
            .sum::<usize>()
            .checked_add(terrain_normals_bytes)
            .and_then(|bytes| bytes.checked_add(owner_bytes))
            .and_then(|bytes| bytes.checked_add(AUXILIARY_BYTES))
            .is_none_or(|bytes| bytes > references::MAX_CPU_BYTES)
        {
            return Err("Instance terrain preparation exceeds the 64 MiB CPU budget".into());
        }
        let mut mesh = Mesh {
            overlays,
            brush_targets,
            ..Default::default()
        };
        let mut records = Vec::<BrushRecord>::new();
        let mut face_bytes = 0usize;
        for brush in prepared.reference_brushes()? {
            self.control.checkpoint()?;
            if brush.file.len() > instances::MAX_FIELD_BYTES {
                return Err("Instance leaf filename exceeds its field limit".into());
            }
            let geometry = BrushGeometry::from_solid(brush.solid)
                .map_err(|error| bounded(&error.to_string()))?;
            let kind = if let Some((class, _)) = brush.visibility_helper {
                SolidOwner::VisibilityHelper(class)
            } else if brush.model.is_some() {
                SolidOwner::Entity
            } else if brush.detail {
                SolidOwner::Detail
            } else {
                SolidOwner::World
            };
            let pool = PoolShape::from_brush(brush.solid, &geometry, kind);
            let has_terrain = brush
                .solid
                .sides
                .iter()
                .any(|side| side.displacement.is_some());
            let mut counts = [0usize; 3];
            let mut additional_bytes = geometry.faces.len() * size_of::<Face>();
            for face in &geometry.faces {
                self.control.checkpoint()?;
                let side = &brush.solid.sides[face.side];
                let additional = if side.displacement.is_some() {
                    let surface = surfaces
                        .get(&FaceId {
                            solid: brush.solid.id,
                            side: side.id,
                        })
                        .ok_or("Instance terrain surface is missing")?;
                    [
                        surface.draw.mesh.positions.len(),
                        surface.draw.triangles.len() * 3,
                        surface.edges.len() * 2,
                    ]
                } else if has_terrain {
                    continue;
                } else {
                    [
                        face.vertices.len(),
                        face.vertices.len().saturating_sub(2) * 3,
                        face.vertices.len() * 2,
                    ]
                };
                additional_bytes += side.material.len();
                if side.displacement.is_none() {
                    additional_bytes += face.vertices.capacity() * size_of::<DVec3>();
                }
                for (count, additional) in counts.iter_mut().zip(additional) {
                    *count = count
                        .checked_add(additional)
                        .ok_or("Instance geometry count overflow")?;
                }
            }
            let [vertex_count, index_count, edge_count] = counts;
            let vertices = mesh
                .vertices
                .len()
                .checked_add(vertex_count)
                .ok_or("Instance vertex count overflow")?;
            let indices = mesh
                .indices
                .len()
                .checked_add(index_count)
                .ok_or("Instance index count overflow")?;
            let edges = mesh
                .edges
                .len()
                .checked_add(edge_count)
                .ok_or("Instance edge count overflow")?;
            let gpu_bytes =
                count_bytes(vertices, indices, edges).ok_or("Instance GPU size overflow")?;
            if !point_budget.fits(vertices, indices, edges)
                || gpu_bytes + point_budget.gpu_bytes > references::MAX_GPU_BYTES
            {
                return Err("Instance contents exceed the geometry vertex/index/edge/triangle/GPU budget; compilation remains available".into());
            }
            let cpu_bytes = gpu_bytes
                .checked_add(
                    (mesh.brushes.len() + 1) * (size_of::<Brush>() + size_of::<BrushRecord>()),
                )
                .and_then(|bytes| bytes.checked_add(AUXILIARY_BYTES)?.checked_add(owner_bytes))
                .and_then(|bytes| {
                    bytes
                        .checked_add(
                            surfaces
                                .values()
                                .map(terrain::Surface::bytes)
                                .sum::<usize>(),
                        )?
                        .checked_add(terrain_normals_bytes)
                })
                .and_then(|bytes| bytes.checked_add(face_bytes)?.checked_add(additional_bytes))
                .and_then(|bytes| {
                    records
                        .iter()
                        .try_fold(bytes, |bytes, record| {
                            bytes.checked_add(record.file.capacity())
                        })?
                        .checked_add(brush.file.len())
                })
                .ok_or("Instance CPU size overflow")?;
            if cpu_bytes > references::MAX_CPU_BYTES {
                return Err("Instance contents exceed the 64 MiB CPU budget".into());
            }
            reserve(&mut mesh.vertices, vertex_count, references::MAX_VERTICES)?;
            reserve(&mut mesh.indices, index_count, references::MAX_INDICES)?;
            reserve(&mut mesh.edges, edge_count, references::MAX_LINES)?;
            reserve(&mut mesh.brushes, 1, instances::MAX_OBJECTS)?;
            reserve(&mut records, 1, instances::MAX_OBJECTS)?;
            let first_vertex = mesh.vertices.len() as u32;
            let first_index = mesh.indices.len() as u32;
            let first_edge = mesh.edges.len() as u32;
            let mut faces = Vec::new();
            faces
                .try_reserve_exact(geometry.faces.len())
                .map_err(|error| error.to_string())?;
            for face in geometry.faces {
                self.control.checkpoint()?;
                let side = &brush.solid.sides[face.side];
                if has_terrain && side.displacement.is_none() {
                    continue;
                }
                let first = mesh.vertices.len() as u32;
                let face_first = mesh.indices.len() as u32;
                let face_edge = mesh.edges.len() as u32;
                let (_, _, _, original_side) = prepared
                    .face_origin(side.id)
                    .filter(|&(owner, file, solid, _)| {
                        (owner, file, solid) == (brush.owner, brush.file, brush.original)
                    })
                    .ok_or("Instance child face provenance missing")?;
                let record = |surface, end, edge_end| Face {
                    original_side,
                    indices: face_first..end,
                    edges: face_edge..edge_end,
                    normal: face.plane.normal,
                    side: source_formats::vmf::Side {
                        id: side.id,
                        plane: side.plane,
                        material: side.material.clone(),
                        u_axis: side.u_axis,
                        v_axis: side.v_axis,
                        rotation: side.rotation,
                        lightmap_scale: side.lightmap_scale,
                        smoothing_groups: side.smoothing_groups,
                        displacement: None,
                        extra_properties: Default::default(),
                        extra: Vec::new(),
                    },
                    surface,
                };
                if side.displacement.is_some() {
                    map_core::surface::validate_projection(side, face.plane.normal, &face.vertices)
                        .and_then(|()| {
                            map_core::surface::validate_lightmap_scale(side.lightmap_scale)
                        })
                        .map_err(|error| {
                            format!("Instance terrain side {original_side}: {error}")
                        })?;
                    let terrain::Surface {
                        draw: surface,
                        edges,
                    } = surfaces
                        .remove(&FaceId {
                            solid: brush.solid.id,
                            side: side.id,
                        })
                        .ok_or("Instance terrain surface is missing")?;
                    if surface.normals.len() != surface.mesh.positions.len()
                        || surface.mesh.base_positions.len() != surface.mesh.positions.len()
                    {
                        return Err(
                            "Instance terrain preview has incomplete vertices or normals".into(),
                        );
                    }
                    for ((position, base), normal) in surface
                        .mesh
                        .positions
                        .iter()
                        .zip(&surface.mesh.base_positions)
                        .zip(&surface.normals)
                    {
                        self.control.checkpoint()?;
                        let position = position.as_vec3();
                        let normal = DVec3::from_array(*normal).as_vec3();
                        let uv = map_core::texel_uv(side, *base).as_vec2();
                        if !position.is_finite() || !normal.is_finite() || !uv.is_finite() {
                            return Err("Instance terrain contains nonrepresentable preview vertices, normals or UVs".into());
                        }
                        mesh.vertices.push(Vertex {
                            position: position.to_array(),
                            normal: normal.to_array(),
                            uv: uv.to_array(),
                            color: [255, 255, 255, 0],
                            lightmap: [0.0, 0.0, -1.0],
                            smoothing: 0,
                            opacity: 1.0,
                            texture_flags: 0,
                            tangent: [0.0; 4],
                            baked_irradiance: [0.0; 3],
                            lighting_receiver: 0,
                        });
                    }
                    for triangle in &surface.triangles {
                        self.control.checkpoint()?;
                        mesh.indices
                            .extend(triangle.map(|index| first + index as u32));
                    }
                    for edge in &edges {
                        self.control.checkpoint()?;
                        for &index in edge {
                            mesh.edges.push(LineVertex {
                                position: surface.mesh.positions[index].as_vec3().to_array(),
                                color: [124, 180, 220, 255],
                            });
                        }
                    }
                    faces.push(record(
                        Surface::Terrain(Box::new(surface)),
                        mesh.indices.len() as u32,
                        mesh.edges.len() as u32,
                    ));
                    continue;
                }
                for &position in &face.vertices {
                    let position = position.as_vec3();
                    let normal = face.plane.normal.as_vec3();
                    let uv = map_core::texel_uv(side, position.as_dvec3()).as_vec2();
                    if !position.is_finite() || !normal.is_finite() || !uv.is_finite() {
                        return Err(
                            "Instance contents contain nonrepresentable preview vertices or UVs"
                                .into(),
                        );
                    }
                    mesh.vertices.push(Vertex {
                        position: position.to_array(),
                        normal: normal.to_array(),
                        uv: uv.to_array(),
                        color: [255, 255, 255, 0],
                        lightmap: [0.0, 0.0, -1.0],
                        smoothing: 0,
                        opacity: 1.0,
                        texture_flags: 0,
                        tangent: [0.0; 4],
                        baked_irradiance: [0.0; 3],
                        lighting_receiver: 0,
                    });
                }
                for index in 1..face.vertices.len() - 1 {
                    mesh.indices
                        .extend([first, first + index as u32, first + index as u32 + 1]);
                }
                for index in 0..face.vertices.len() {
                    for position in [
                        face.vertices[index],
                        face.vertices[(index + 1) % face.vertices.len()],
                    ] {
                        mesh.edges.push(LineVertex {
                            position: position.as_vec3().to_array(),
                            color: [124, 180, 220, 255],
                        });
                    }
                }
                faces.push(record(
                    Surface::Polygon(face.vertices),
                    mesh.indices.len() as u32,
                    mesh.edges.len() as u32,
                ));
            }
            let bounds = mesh.vertices[first_vertex as usize..]
                .iter()
                .map(|vertex| DVec3::from_array(vertex.position.map(f64::from)))
                .fold(
                    [DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)],
                    |bounds, point| [bounds[0].min(point), bounds[1].max(point)],
                );
            let entry = Brush {
                owner: brush.owner,
                solid: brush.solid.id,
                kind,
                pool,
                faces,
                vertices: first_vertex..mesh.vertices.len() as u32,
                indices: first_index..mesh.indices.len() as u32,
                edges: first_edge..mesh.edges.len() as u32,
            };
            face_bytes = face_bytes
                .checked_add(entry.face_bytes())
                .ok_or("Instance face storage overflow")?;
            mesh.brushes.push(entry);
            let child_entity = brush
                .model
                .or_else(|| brush.visibility_helper.map(|(_, entity)| entity))
                .map(|entity| {
                    prepared
                        .entity_origin(entity.id)
                        .filter(|&(owner, file, _)| (owner, file) == (brush.owner, brush.file))
                        .map(|(_, _, child)| child)
                        .ok_or("Instance brush entity provenance missing")
                })
                .transpose()?;
            records.push(BrushRecord {
                bounds,
                file: brush.file.to_owned(),
                child: brush.original,
                child_entity,
            });
            let owner = owners
                .iter_mut()
                .find(|owner| owner.id == brush.owner)
                .ok_or("Instance owner missing")?;
            owner.include(bounds);
            if let Some(entity) = brush.model {
                if entity.solids[0].id == brush.solid.id {
                    owner.brush_models += 1;
                }
                owner.model_brushes += 1;
            } else if brush.visibility_helper.is_some() {
                owner.visibility_brushes += 1;
            } else if brush.detail {
                owner.detail_brushes += 1;
            } else {
                owner.world_brushes += 1;
            }
            if allocation(
                &mesh,
                &records,
                records.capacity(),
                &owners,
                owners.capacity(),
            )
            .and_then(|bytes| bytes.checked_add(source_bytes)?.checked_add(face_bytes))
            .and_then(|bytes| {
                bytes
                    .checked_add(
                        surfaces
                            .values()
                            .map(terrain::Surface::bytes)
                            .sum::<usize>(),
                    )?
                    .checked_add(terrain_normals_bytes)
            })
            .is_none_or(|bytes| bytes > references::MAX_CPU_BYTES)
            {
                return Err(
                    "Instance contents exceed the 64 MiB retained CPU capacity budget".into(),
                );
            }
        }
        if !surfaces.is_empty() {
            return Err("Instance terrain has unconsumed prepared surfaces".into());
        }
        let dependencies = prepared.dependencies().cloned();
        if let Some(guard) = &dependencies {
            guard
                .verify(&self.control)
                .map_err(|error| bounded(&error.to_string()))?;
        }
        self.control.checkpoint()?;
        let cpu_bytes = allocation(
            &mesh,
            &records,
            records.capacity(),
            &owners,
            owners.capacity(),
        )
        .and_then(|bytes| bytes.checked_add(source_bytes)?.checked_add(face_bytes))
        .and_then(|bytes| bytes.checked_add(edit.as_ref().map_or(0, |edit| edit.text.len())))
        .and_then(|bytes| bytes.checked_add(terrain_normals_bytes))
        .ok_or("Instance CPU size overflow")?;
        if cpu_bytes > references::MAX_CPU_BYTES {
            return Err("Instance contents exceed the 64 MiB retained CPU capacity budget".into());
        }
        let gpu_bytes = count_bytes(mesh.vertices.len(), mesh.indices.len(), mesh.edges.len())
            .and_then(|bytes| bytes.checked_add(point_budget.gpu_bytes))
            .ok_or("Instance GPU size overflow")?;
        let diagnostics=report.diagnostics.iter().take(MAX_DIAGNOSTICS).map(|diagnostic|json!({"level":format!("{:?}",diagnostic.level).to_ascii_lowercase(),"object":diagnostic.object,"message":bounded(&diagnostic.message),"message_truncated":diagnostic.message.len()>instances::MAX_FIELD_BYTES})).collect();
        Ok(Ready {
            mesh: Arc::new(mesh),
            terrain_normals,
            key: self.key.clone(),
            owners,
            brushes: records,
            dependencies,
            edit,
            stats: prepared.stats().cloned().unwrap_or_default(),
            diagnostics,
            diagnostics_truncated: report.diagnostics.len() > MAX_DIAGNOSTICS,
            cpu_bytes,
            gpu_bytes,
            points,
            point_budget,
            control: self.control.clone(),
        })
    }
}

impl Session {
    pub fn instance_contents_serial(&self) -> u64 {
        self.instance_contents.render_serial
    }

    pub fn instance_contents_render_guard(&self, enabled: bool) -> RenderGuard {
        RenderGuard {
            serial: self.instance_contents.render_serial,
            enabled,
        }
    }

    pub fn verify_instance_contents_render(&mut self, guard: &RenderGuard) -> Result<(), String> {
        self.ensure_not_closing()?;
        if guard.enabled {
            self.preflight_instance_contents();
            if self.instance_contents.render_serial != guard.serial {
                return Err("Instance contents changed during the frame; render again".into());
            }
        }
        Ok(())
    }

    pub(super) fn invalidate_instance_contents_render(&mut self) {
        self.instance_contents.render_serial = self.instance_contents.render_serial.wrapping_add(1);
    }

    pub fn begin_instance_contents_refresh(&mut self, actor: Actor) -> Result<Request, String> {
        self.begin_contents(actor, None)
    }

    fn begin_contents(
        &mut self,
        actor: Actor,
        edit: Option<edit::Proposal>,
    ) -> Result<Request, String> {
        if self.closing {
            return Err("The editor is closing".into());
        }
        if self.instance_contents.worker.busy() {
            return Err("Wait for the active instance contents worker to finish".into());
        }
        if self.instance_contents.preview.is_some() {
            return Err("Save or discard the child preview before refreshing".into());
        }
        self.instance_contents.pending = None;
        self.instance_contents.serial = self.instance_contents.serial.wrapping_add(1);
        self.instance_contents.ready = None;
        self.invalidate_instance_model_preview();
        self.instance_contents.error = None;
        self.invalidate_instance_contents_render();
        let has_instances = instances::requires_source(self.document.vmf());
        let admission = (|| {
            let vmf = self.document.vmf();
            if !has_instances {
                instances::parameter_declaration(vmf)
                    .map_err(|problem| bounded(&problem.message))?;
                return Ok(None);
            }
            if vmf.object_ids().take(instances::MAX_OBJECTS + 1).count() > instances::MAX_OBJECTS
                || vmf.side_ids().take(instances::MAX_SIDES + 1).count() > instances::MAX_SIDES
            {
                return Err(
                    "Instance contents exceed the compiler's root object/side limits".into(),
                );
            }
            let mut count = 0;
            for entity in vmf
                .entities
                .iter()
                .filter(|entity| !entity.hidden && is_reference(entity))
            {
                count += 1;
                if count > instances::MAX_INSTANCES {
                    return Err(format!(
                        "Instance contents exceed {} visible references",
                        instances::MAX_INSTANCES
                    ));
                }
                instances::helper_admission(entity)?;
            }
            let location = if instances::requires_source(vmf) {
                Some(self.instance_location().map_err(|error| bounded(&error))?)
            } else {
                None
            };
            Ok(location)
        })();
        let location = match admission {
            Ok(location) => location,
            Err(error) => {
                self.instance_contents.status = "failed";
                self.instance_contents.error = Some(error.clone());
                return Err(error);
            }
        };
        let worker = self
            .instance_contents
            .worker
            .begin()
            .ok_or("Wait for the active instance contents worker to finish")?;
        let key = Key::capture(self);
        let control = compiler::Control::default();
        let token = self.instance_contents.serial;
        let identity = Arc::new(());
        self.instance_contents.pending = Some(Pending {
            token,
            edit_owner: edit.as_ref().map(|proposal| proposal.actor),
            identity: identity.clone(),
            control: control.clone(),
            key: key.clone(),
        });
        self.instance_contents.status = "loading";
        self.log(actor, "refreshing instance contents");
        Ok(Request {
            token,
            identity,
            control,
            key,
            vmf: has_instances.then(|| self.document.vmf().clone()),
            location,
            game: self.game.clone(),
            definitions: self.definitions.clone(),
            edit,
            worker,
        })
    }

    pub fn finish_instance_contents_refresh(
        &mut self,
        actor: Actor,
        result: RefreshResult,
    ) -> Result<Value, String> {
        if self
            .instance_contents
            .pending
            .as_ref()
            .is_none_or(|pending| {
                pending.token != result.token || !Arc::ptr_eq(&pending.identity, &result.identity)
            })
        {
            return Err("Instance contents result belongs to an expired request".into());
        }
        let editing = self
            .instance_contents
            .pending
            .take()
            .is_some_and(|pending| pending.edit_owner.is_some());
        if self.instance_contents.serial != result.token
            || !result.key.current(self)
            || self.closing
        {
            if self.instance_contents.serial == result.token {
                self.instance_contents.status = "stale";
                self.instance_contents.error =
                    Some("Map, referring path or entity definitions changed while resolving instance contents".into());
                self.invalidate_instance_contents_render();
            }
            return Err("Instance contents result is stale; Refresh again".into());
        }
        let prepared = if result.control.cancelled() {
            Err("Instance contents refresh cancelled".into())
        } else {
            result.result.and_then(|ready| {
                ready.verify(self)?;
                if let Some(edit) = &ready.edit {
                    edit.keep_links(self)?;
                }
                Ok(ready)
            })
        };
        match prepared {
            Ok(mut ready) => {
                self.instance_contents.preview = ready.edit.take().map(Arc::new);
                self.instance_contents.status = if ready.owners.is_empty() {
                    "empty"
                } else {
                    "ready"
                };
                self.instance_contents.error = None;
                self.instance_contents.ready = Some(Arc::new(ready));
            }
            Err(error) => {
                self.instance_contents.status = if result.control.cancelled() {
                    "cancelled"
                } else {
                    "failed"
                };
                self.instance_contents.error = Some(bounded(&error));
            }
        }
        self.invalidate_instance_contents_render();
        self.log(
            actor,
            format!("instance contents {}", self.instance_contents.status),
        );
        if editing && let Some(error) = &self.instance_contents.error {
            return Err(error.clone());
        }
        self.inspect_instance_contents(0, MAX_ROWS)
    }

    pub fn preflight_instance_contents(&mut self) -> bool {
        if let Some(pending) = &self.instance_contents.pending
            && !pending.key.current(self)
        {
            let _ = pending.control.cancel();
        }
        let error = self
            .instance_contents
            .ready
            .as_ref()
            .and_then(|ready| ready.verify(self).err());
        if let Some(error) = error {
            self.instance_contents.ready = None;
            self.invalidate_instance_model_preview();
            self.instance_contents.status = "stale";
            self.instance_contents.error = Some(error);
            self.invalidate_instance_contents_render();
            self.instance_contents.presentation_key = None;
            return true;
        }
        let model_owners = self.instance_contents.ready.as_ref().map(|ready| {
            ready
                .owners
                .iter()
                .filter(|owner| self.instance_owner_enabled(owner))
                .map(|owner| owner.id)
                .collect::<BTreeSet<_>>()
        });
        if self
            .cached_instance_models()
            .is_some_and(|cached| Some(&cached.owners) != model_owners.as_ref())
        {
            self.invalidate_instance_model_preview();
        }
        let key = self.instance_contents.ready.as_ref().map(|ready| {
            (
                self.instance_contents_suppression(),
                ready
                    .owners
                    .iter()
                    .filter(|owner| self.instance_owner_visible(owner))
                    .map(|owner| owner.id)
                    .collect::<Vec<_>>(),
            )
        });
        if key != self.instance_contents.presentation_key {
            self.instance_contents.presentation_key = key;
            self.invalidate_instance_contents_render();
            return true;
        }
        false
    }

    pub fn cancel_instance_contents_refresh(
        &mut self,
        actor: Actor,
        token: u64,
    ) -> Result<Value, String> {
        let pending = self
            .instance_contents
            .pending
            .as_ref()
            .filter(|pending| pending.token == token)
            .ok_or("Instance contents request token is expired")?;
        if let Some(owner) = pending.edit_owner {
            edit::authorize(owner, actor)?;
        }
        pending.control.cancel()?;
        self.instance_contents.status = "cancelled";
        self.invalidate_instance_contents_render();
        self.log(actor, "cancelled instance contents refresh");
        self.inspect_instance_contents(0, MAX_ROWS)
    }

    pub fn fail_instance_contents_refresh(
        &mut self,
        actor: Actor,
        token: u64,
        error: String,
    ) -> Result<Value, String> {
        let Some(pending) = self
            .instance_contents
            .pending
            .as_ref()
            .filter(|pending| pending.token == token)
        else {
            return Err("Instance contents request token is expired".into());
        };
        let current = self.instance_contents.serial == token && pending.key.current(self);
        if let Some(pending) = self.instance_contents.pending.take() {
            let _ = pending.control.cancel();
        }
        if !current {
            return Err("Instance contents request is stale".into());
        }
        self.instance_contents.ready = None;
        self.instance_contents.status = "failed";
        self.instance_contents.error = Some(bounded(&error));
        self.invalidate_instance_contents_render();
        self.log(actor, "instance contents worker could not start");
        self.inspect_instance_contents(0, MAX_ROWS)
    }

    pub fn clear_instance_contents(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        if token != self.instance_contents.serial {
            return Err("Instance contents snapshot token is expired".into());
        }
        if self.instance_contents.worker.busy() {
            return Err("Cancel and wait for the instance contents worker before Clear".into());
        }
        if let Some(edit) = &self.instance_contents.preview {
            edit::authorize(edit.actor, actor)?;
        }
        self.reset_instance_contents();
        self.preflight_rope_preview();
        self.log(actor, "cleared instance contents");
        self.inspect_instance_contents(0, MAX_ROWS)
    }

    pub(super) fn require_saved_instance_sources(&self) -> Result<(), String> {
        if self.instance_contents.preview.is_some()
            || self
                .instance_contents
                .pending
                .as_ref()
                .is_some_and(|pending| pending.edit_owner.is_some())
        {
            return Err("Save or discard the instance source preview first".into());
        }
        Ok(())
    }

    pub(super) fn reset_instance_contents(&mut self) {
        self.instance_contents.preview = None;
        self.invalidate_instance_contents();
    }

    pub(super) fn invalidate_instance_contents(&mut self) {
        self.invalidate_instance_model_preview();
        self.invalidate_instance_contents_render();
        if let Some(pending) = self.instance_contents.pending.take() {
            let _ = pending.control.cancel();
        }
        self.instance_contents.serial = self.instance_contents.serial.wrapping_add(1);
        self.instance_contents.ready = None;
        self.instance_contents.status = "not_loaded";
        self.instance_contents.error = None;
        self.instance_contents.rendered_report = Value::Null;
        self.instance_contents.presentation_key = None;
    }

    fn instance_contents_suppression(&self) -> Option<&'static str> {
        if self.face_mode {
            Some("faces_mode")
        } else if self.rope_surface_picking()
            || self.other_viewport_pick_active()
            || self.measurement_picking()
            || !self.component_selection().is_empty()
            || self.paint_enabled()
            || ((!std::ptr::eq(self.render_document(), &self.document)
                || self.transform_preview().is_some())
                && !self.previewing_point_placement())
            || self.block_preview.is_some()
        {
            Some("active_editing_tool_or_draft")
        } else {
            None
        }
    }

    fn current_instance_contents(&self) -> Option<&Ready> {
        self.current_instance_snapshot().map(Arc::as_ref)
    }

    fn current_instance_snapshot(&self) -> Option<&Arc<Ready>> {
        self.instance_contents
            .ready
            .as_ref()
            .filter(|ready| ready.verify(self).is_ok())
    }

    fn instance_owner_enabled(&self, owner: &Owner) -> bool {
        if self
            .document
            .entity(owner.id)
            .is_none_or(|entity| entity.hidden)
        {
            return false;
        }
        if self.editor_object_hidden(map_core::ObjectId::Entity(owner.id)) {
            return false;
        }
        true
    }

    fn instance_owner_visible(&self, owner: &Owner) -> bool {
        if !self.instance_owner_enabled(owner) {
            return false;
        }
        let helper = [
            owner.origin - DVec3::splat(map_core::query::POINT_ENTITY_HALF_SIZE),
            owner.origin + DVec3::splat(map_core::query::POINT_ENTITY_HALF_SIZE),
        ];
        let bounds = self.instance_owner_bounds(owner).map_or(helper, |bounds| {
            [bounds[0].min(helper[0]), bounds[1].max(helper[1])]
        });
        self.working_region_bounds_visible(Some(bounds))
            && self.working_region_filter_matches(&self.document, ObjectId::Entity(owner.id))
    }

    fn visible_instance_owners(&self, ready: &Ready) -> BTreeSet<u32> {
        ready
            .owners
            .iter()
            .filter(|owner| self.instance_owner_visible(owner))
            .map(|owner| owner.id)
            .collect()
    }

    fn instance_report(
        &mut self,
        view: render::ViewOptions,
        camera: &render::Camera,
        selected: &HashSet<ObjectId>,
        offset: usize,
        limit: usize,
    ) -> Value {
        let enabled = view.instance_contents;
        let sky = view.sky_for_camera(camera);
        let snapshot = self.current_instance_snapshot().cloned();
        let ready = snapshot.as_deref();
        let suppression = self.instance_contents_suppression();
        let models = self.cached_instance_models();
        let model_geometry = models
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok());
        let model_error = models
            .as_ref()
            .and_then(|cached| cached.result.as_ref().err());
        let complete = ready.is_some_and(|ready| {
            ready.point_budget.models == 0 || models.is_none() || model_geometry.is_some()
        });
        let available = complete
            && ready.is_some_and(|ready| {
                !ready.mesh.indices.is_empty()
                    || ready.points.iter().any(|point| !point.model)
                    || model_geometry.is_some_and(|geometry| !geometry.bounds.is_empty())
            });
        let (visible, displayed) = ready
            .map(|ready| {
                let owners = self.visible_instance_owners(ready);
                let outlined =
                    |owner| view.selection_outlines && selected.contains(&ObjectId::Entity(owner));
                let baked = self.baked_surfaces_visible();
                let displayed = enabled
                    && available
                    && suppression.is_none()
                    && (view.rope_preview
                        && self.rope_preview_frame().is_some_and(|frame| {
                            frame.preview.links.iter().any(|link| {
                                link.source != link.owner && owners.contains(&link.owner)
                            })
                        })
                        || model_geometry.is_some_and(|geometry| {
                            geometry.bounds.keys().any(|owner| owners.contains(owner))
                        })
                        || ready.points.iter().any(|point| {
                            owners.contains(&point.owner)
                                && (point.has_marker(self, view) || outlined(point.owner))
                        })
                        || ready.mesh.brushes.iter().any(|brush| {
                            owners.contains(&brush.owner)
                                && (!baked || outlined(brush.owner))
                                && (self.instance_brush_interactive(brush, view)
                                    || !baked && self.instance_brush_shows_sky(brush, sky))
                        }));
                (owners.len(), displayed)
            })
            .unwrap_or_default();
        let stored = if self.instance_contents.status.is_empty() {
            "not_loaded"
        } else {
            self.instance_contents.status
        };
        let status = if !enabled {
            "disabled"
        } else if model_error.is_some() {
            "model_unavailable"
        } else if suppression.is_some() && available {
            "context_suppressed"
        } else {
            stored
        };
        let rows = ready
            .map(|ready| {
                ready
                    .owners
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .map(|owner| {
                        let mut row = owner.json();
                        row["point_helpers"] = owner.point_helpers.into();
                        row["visibility_brushes"] = owner.visibility_brushes.into();
                        row["bounds"] = json!(
                            self.instance_owner_bounds(owner)
                                .map(|bounds| bounds.map(|point| point.to_array()))
                        );
                        row["editor_hidden"] =
                            json!(self.editor_object_hidden(ObjectId::Entity(owner.id)));
                        row["display_eligible"] = json!(self.instance_owner_visible(owner));
                        row
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let model_brushes = ready.map_or(0, |ready| {
            ready
                .owners
                .iter()
                .map(|owner| owner.model_brushes)
                .sum::<usize>()
        });
        let summary = ready.map_or_else(
            || match stored {
                "loading" => "Refreshing instance contents…",
                "cancelled" => "Instance refresh cancelled",
                "stale" => "Instance contents changed; refresh to display them",
                "failed" => "Instance refresh failed",
                "empty" => "No visible instances to display",
                _ => "Not loaded yet",
            }.to_owned(),
            |ready| {
                if ready.stats.instances == 0 {
                    return "No visible instances to display".into();
                }
                let display = if displayed {
                    "displayed"
                } else if !enabled {
                    "display is off"
                } else if model_error.is_some() {
                    "model display unavailable"
                } else if !complete {
                    "model display has not loaded"
                } else if !available {
                    "no displayable geometry"
                } else if suppression.is_some() {
                    "temporarily hidden"
                } else {
                    "hidden by view or editor visibility settings"
                };
                let bodies = if model_brushes == 0 {
                    String::new()
                } else {
                    format!(" · {model_brushes} model brush{}", if model_brushes == 1 { "" } else { "es" })
                };
                let point_count = ready.points.len() - ready.stats.static_props - ready.stats.runtime_props;
                let points = if point_count == 0 {
                    String::new()
                } else {
                    format!(" · {}", crate::count::count(point_count, "point helper", "point helpers"))
                };
                let visibility = ready.owners.iter().map(|owner| owner.visibility_brushes).sum::<usize>();
                let helpers = if visibility == 0 {
                    String::new()
                } else {
                    format!(" · {}", crate::count::count(visibility, "visibility brush", "visibility brushes"))
                };
                format!(
                    "{} instance{} from {} file{} · {} world brush{} and {} detail brush{}{bodies}{helpers}{points} · {display}",
                    ready.stats.instances,
                    if ready.stats.instances == 1 { "" } else { "s" },
                    ready.stats.files,
                    if ready.stats.files == 1 { "" } else { "s" },
                    ready.stats.world_brushes,
                    if ready.stats.world_brushes == 1 { "" } else { "es" },
                    ready.stats.detail_brushes,
                    if ready.stats.detail_brushes == 1 { "" } else { "es" },
                )
            },
        );
        let brushes = ready
            .map(|ready| {
                ready
                    .mesh
                    .brushes
                    .iter()
                    .zip(&ready.brushes)
                    .take(MAX_ROWS)
                    .map(|(brush, record)| {
                        let mut row = record.provenance(brush);
                        row["detail"] = (brush.kind == SolidOwner::Detail).into();
                        row["bounds"] = json!(record.bounds.map(|point| point.to_array()));
                        row
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let faces = ready
            .map(|ready| {
                ready
                    .mesh
                    .brushes
                    .iter()
                    .zip(&ready.brushes)
                    .flat_map(|(brush, record)| {
                        brush
                            .faces
                            .iter()
                            .map(move |face| face_json(face, brush, record))
                    })
                    .take(MAX_ROWS)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let face_count = ready.map_or(0, |ready| {
            ready
                .mesh
                .brushes
                .iter()
                .map(|record| record.faces.len())
                .sum::<usize>()
        });
        let mut report = json!({
            "token":self.instance_contents.serial,"status":status,"state":stored,"summary":summary,
            "child_preview":self.instance_contents.preview.as_deref().map(edit::Preview::report),
            "child_preview_current":self.instance_contents.preview.is_some() && ready.is_some(),
            "requested":enabled,"displayed":displayed,"available":available,
            "loading":self.instance_contents.pending.is_some(),
            "worker_active":self.instance_contents.worker.busy(),
            "cancellable":self.instance_contents.pending.as_ref().is_some_and(|pending|!pending.control.cancelled()),
            "suppression_reason":suppression,"error":model_error.or(self.instance_contents.error.as_ref()),
            "source":ready.map(|ready|ready.key.json()),"stats":ready.map(|ready|&ready.stats),
            "owners":rows,"total":ready.map_or(0,|ready|ready.owners.len()),"offset":offset,"limit":limit,
            "has_more":ready.is_some_and(|ready|ready.owners.len()>offset.saturating_add(limit)),
            "visible_owners":visible,"brushes":brushes,"brushes_total":ready.map_or(0,|ready|ready.brushes.len()),
            "brushes_truncated":ready.is_some_and(|ready|ready.brushes.len()>MAX_ROWS),
            "face_provenance":faces,"face_provenance_total":face_count,"face_provenance_truncated":face_count>MAX_ROWS,
            "diagnostics":ready.map(|ready|&ready.diagnostics),"diagnostics_truncated":ready.is_some_and(|ready|ready.diagnostics_truncated),
            "geometry":ready.map(|ready|json!({"vertices":ready.mesh.vertices.len(),"indices":ready.mesh.indices.len(),"line_vertices":ready.mesh.edges.len(),"triangles":ready.mesh.indices.len()/3,"cpu_bytes":ready.cpu_bytes,"gpu_bytes":ready.gpu_bytes,"parent_normal_faces":ready.terrain_normals.len(),"parent_normal_vertices":ready.terrain_normals.values().map(|value|value.normals.len()).sum::<usize>()})),
            "policy":"read_only_brush_terrain_prop_point_helper_root_owner_picking",
            "authoring_bounds":"ordinary_root_objects_unchanged","limits":limits(),
            "light_value_bindings":super::instance_reference::light_value_binding_scope()
        });
        if ready.is_some_and(|ready| ready.stats.fog_controllers > 0) {
            report["fog_preview"] =
                json!({"available":false,"helper_available":complete,"reason":FOG_PREVIEW_REASON});
        }
        if ready.is_some_and(|ready| {
            ready.stats.environment_lights > 0
                || ready.stats.point_lights > 0
                || ready.stats.spot_lights > 0
        }) {
            report["static_light_preview"] = json!({
                "available":complete,
                "reason":ENVIRONMENT_LIGHT_PREVIEW_REASON
            });
        }
        if let Some(ready) = ready.filter(|ready| ready.stats.brush_models > 0) {
            let authored = ready
                .owners
                .iter()
                .map(|owner| owner.brush_models)
                .sum::<usize>();
            report["brush_model_preview"] = json!({
                "available":authored > 0,
                "reason":BRUSH_MODEL_PREVIEW_REASON,
                "authored_models":authored,
                "body_brushes":model_brushes,
                "invisible_volumes":ready.stats.brush_models - authored,
                "consumed_origin_brushes":ready.stats.consumed_origin_brushes,
                "preparation":"resolved",
                "brush_texture_shadows":ready.key.brush_texture_shadows,
                "deferred_checks":["native_compilation"],
            });
        }
        if ready.is_some_and(|ready| {
            ready
                .dependencies
                .as_ref()
                .is_some_and(DependencyGuard::tracks_materials)
        }) {
            report["limits"]["brush_model_materials"] = json!({
                "bytes":instances::MAX_PREVIEW_MATERIAL_BYTES,
                "metadata_bytes":instances::MAX_PREVIEW_MATERIAL_METADATA,
                "logical_paths":instances::MAX_PREVIEW_MATERIAL_PATHS,
                "physical_paths":instances::MAX_PREVIEW_MATERIAL_PATHS,
                "lookup_rows":instances::MAX_PREVIEW_MATERIAL_LOOKUPS,
            });
        }
        if let Some(ready) = ready.filter(|ready| ready.stats.static_props > 0) {
            report["static_prop_preview"] = self.instance_models_json(ready, false);
        }
        if let Some(ready) = ready.filter(|ready| ready.stats.runtime_props > 0) {
            report["runtime_prop_preview"] = self.instance_models_json(ready, true);
        }
        for (key, _, field, reason) in HELPER_PREVIEWS {
            if report["stats"][key].as_u64().is_some_and(|count| count > 0) {
                report[field] = json!({"available":complete, "reason":reason});
            }
        }
        report
    }

    pub fn inspect_instance_contents(
        &mut self,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        if limit == 0 || limit > MAX_ROWS {
            return Err(format!("Instance contents limit must be 1..{MAX_ROWS}"));
        }
        self.preflight_instance_contents();
        Ok(self.instance_report(
            self.view(),
            &self.camera(),
            &self.displayed_selection().0,
            offset,
            limit,
        ))
    }

    pub(super) fn instance_contents_visible(&self, enabled: bool) -> bool {
        enabled
            && self.instance_contents.ready.is_some()
            && self.instance_contents_suppression().is_none()
            && self
                .cached_instance_models()
                .is_none_or(|cached| cached.result.is_ok())
    }

    pub(super) fn instance_contents_preview(
        &mut self,
        view: render::ViewOptions,
        camera: &render::Camera,
        selected: &HashSet<ObjectId>,
    ) -> Presentation {
        let enabled = view.instance_contents;
        self.preflight_instance_contents();
        if enabled
            && self.instance_contents_suppression().is_none()
            && let Some(ready) = self.current_instance_contents()
            && ready.point_budget.models > 0
        {
            self.prepare_instance_models(ready);
        }
        let report = self.instance_report(view, camera, selected, 0, MAX_ROWS);
        let cached = self.cached_instance_models();
        let ready = self
            .instance_contents_visible(enabled)
            .then(|| self.current_instance_contents())
            .flatten();
        let owners = ready
            .map(|ready| self.visible_instance_owners(ready))
            .unwrap_or_default();
        let geometry = cached
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok())
            .filter(|_| ready.is_some());
        let remaining = ready.map_or_else(Default::default, |ready| references::MeshBudget {
            vertices: references::MAX_VERTICES
                - ready.mesh.vertices.len()
                - ready.point_budget.vertices
                - geometry.map_or(0, |g| g.vertices),
            indices: references::MAX_INDICES
                - ready.mesh.indices.len()
                - ready.point_budget.indices
                - geometry.map_or(0, |g| g.indices),
            gpu_bytes: references::MAX_GPU_BYTES
                - geometry.map_or(ready.gpu_bytes, |g| g.gpu_bytes),
        });
        Presentation {
            remaining,
            mesh: ready.map(|ready| ready.mesh.clone()),
            points: ready.map(|ready| ready.points.clone()).unwrap_or_default(),
            terrain_normals: ready
                .map(|ready| ready.terrain_normals.clone())
                .unwrap_or_default(),
            model_sources: geometry
                .map(|geometry| {
                    geometry
                        .sources
                        .iter()
                        .filter(|source| owners.contains(&source.owner))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            models: geometry
                .map(|geometry| {
                    geometry
                        .instances
                        .iter()
                        .filter(|instance| match instance.id {
                            ObjectId::Entity(id) => owners.contains(&id),
                            _ => false,
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            owners,
            report,
        }
    }

    fn instance_brush_shows_sky(&mut self, brush: &Brush, sky: render::sky::Preview) -> bool {
        sky.active()
            && brush.faces.iter().any(|face| {
                let id = self.materials.load(&self.game, &face.side.material);
                let info = self.materials.get(id);
                sky.for_surface(info.sky, info.sky3d_eligible).active()
            })
    }

    pub(super) fn instance_brush_interactive(
        &mut self,
        brush: &Brush,
        view: render::ViewOptions,
    ) -> bool {
        view.tool_textures
            || !self
                .materials
                .all_tools(&self.game, brush.faces.iter().map(|face| &face.side))
    }

    fn instance_owner_under_ray(&self, owner: &Owner, ray: &Ray) -> bool {
        self.instance_owner_visible(owner)
            && self
                .instance_owner_bounds(owner)
                .is_some_and(|[low, high]| map_core::query::ray_intersects_bounds(ray, low, high))
    }

    fn instance_brush_surface(
        &mut self,
        ready: &Ready,
        owner: u32,
        ray: &Ray,
        view: render::ViewOptions,
        triggers: Triggers,
    ) -> Option<SurfaceHit> {
        ready
            .mesh
            .brushes
            .iter()
            .zip(&ready.brushes)
            .filter(|(brush, record)| {
                brush.owner == owner
                    && map_core::query::ray_intersects_bounds(
                        ray,
                        record.bounds[0],
                        record.bounds[1],
                    )
                    && self.instance_brush_interactive(brush, view)
                    && triggers.includes(brush.faces.iter().map(|face| &face.side))
            })
            .flat_map(|(brush, _)| &brush.faces)
            .filter_map(|face| face_intersection(face, ray))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(distance, normal)| SurfaceHit {
                hit: Hit {
                    object: ObjectId::Entity(owner),
                    solid: None,
                    side: None,
                    distance,
                    point: ray.origin + ray.direction * distance,
                },
                normal,
                terrain_vertex: None,
            })
    }

    pub(super) fn instance_placement_surface(
        &mut self,
        ids: &[ObjectId],
        ray: &Ray,
        triggers: Triggers,
    ) -> Result<Option<SurfaceHit>, String> {
        let view = self.view();
        if !view.instance_contents {
            return Ok(None);
        }
        self.preflight_instance_contents();
        let Some(ready) = self.instance_contents.ready.clone() else {
            if self
                .document
                .vmf()
                .entities
                .iter()
                .any(|entity| !entity.hidden && is_reference(entity))
            {
                return Err("Load instance contents or turn them off before placement".into());
            }
            return Ok(None);
        };
        self.require_saved_instance_sources()?;
        if self.instance_contents_suppression().is_some() && !self.is_transform_of_placement() {
            return Err(
                "Finish the active tool or turn off instance contents before placement".into(),
            );
        }
        let models = (ready.point_budget.models > 0).then(|| self.prepare_instance_models(&ready));
        let geometry = models
            .as_ref()
            .map(|cached| cached.result.as_ref())
            .transpose()
            .map_err(Clone::clone)?;
        let mut nearest = None;
        for owner in &ready.owners {
            let id = ObjectId::Entity(owner.id);
            if ids.contains(&id) || !self.instance_owner_under_ray(owner, ray) {
                continue;
            }
            nearest = geometry
                .into_iter()
                .flat_map(|geometry| &geometry.instances)
                .filter(|instance| instance.id == id && instance.has_geometry())
                .filter_map(|instance| instance.pick_surface(ray))
                .chain(self.instance_brush_surface(&ready, owner.id, ray, view, triggers))
                .chain(nearest)
                .min_by(|a, b| a.hit.distance.total_cmp(&b.hit.distance));
        }
        Ok(nearest)
    }

    pub(super) fn placement_target_visible(&self, target: ObjectId) -> bool {
        if let ObjectId::Entity(id) = target
            && let Some(ready) = &self.instance_contents.ready
            && let Some(owner) = ready.owners.iter().find(|owner| owner.id == id)
        {
            return self.instance_owner_visible(owner);
        }
        self.working_object_visible(self.render_document(), target)
    }

    pub(super) fn placement_guard(&self) -> PlacementGuard {
        let view = self.view();
        PlacementGuard {
            enabled: view.instance_contents,
            token: self
                .instance_contents
                .ready
                .as_ref()
                .filter(|ready| view.instance_contents && !ready.owners.is_empty())
                .map(|_| self.instance_contents.serial),
            tool_textures: view.tool_textures,
            model_epoch: self.models.borrow().reload_generation(),
            content_epoch: self.content_epoch,
        }
    }

    pub(super) fn check_placement_guard(
        &self,
        expected: PlacementGuard,
        full: bool,
    ) -> Result<(), String> {
        if self.placement_guard() != expected {
            return Err("Placement surfaces changed. Preview placement again".into());
        }
        if expected.token.is_some()
            && let Some(ready) = &self.instance_contents.ready
        {
            ready.verify(self)?;
            if ready.point_budget.models > 0 && self.cached_instance_models().is_none() {
                return Err("Instance models changed. Preview placement again".into());
            }
            if full && let Some(guard) = &ready.dependencies {
                guard
                    .verify(&ready.control)
                    .map_err(|error| bounded(&error.to_string()))?;
            }
        }
        Ok(())
    }

    pub(super) fn instance_contents_hits(
        &mut self,
        ray: &Ray,
        view: render::ViewOptions,
    ) -> InstanceHits {
        self.preflight_instance_contents();
        if !view.instance_contents
            || self.instance_contents_suppression().is_some()
            || !ray.origin.is_finite()
        {
            return InstanceHits::default();
        }
        let Some(direction) = ray.direction.try_normalize() else {
            return InstanceHits::default();
        };
        let ray = Ray {
            origin: ray.origin,
            direction,
        };
        let Some(ready) = self.instance_contents.ready.clone() else {
            return InstanceHits::default();
        };
        let models = (ready.point_budget.models > 0).then(|| self.prepare_instance_models(&ready));
        let geometry = models
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok());
        if models.as_ref().is_some_and(|cached| cached.result.is_err()) {
            return InstanceHits::default();
        }
        let mut hits = Vec::new();
        for owner in &ready.owners {
            if !self.instance_owner_under_ray(owner, &ray) {
                continue;
            }
            let nearest = geometry
                .into_iter()
                .flat_map(|geometry| &geometry.instances)
                .filter(|instance| instance.id == ObjectId::Entity(owner.id))
                .filter_map(|instance| {
                    if instance.has_geometry() {
                        instance.pick(&ray).map(|hit| hit.distance)
                    } else {
                        let (mins, maxs) = instance.bounds();
                        map_core::query::ray_box(&ray, mins, maxs)
                    }
                })
                .chain(
                    ready
                        .points
                        .iter()
                        .filter(|point| {
                            point.owner == owner.id
                                && (!point.model
                                    || geometry
                                        .is_some_and(|g| g.fallback.contains_key(&point.entity.id)))
                        })
                        .filter_map(|point| point.pick(&ray)),
                )
                .min_by(f64::total_cmp);
            let brush = self.instance_brush_surface(&ready, owner.id, &ray, view, Triggers::Hit);
            let nearest = nearest
                .into_iter()
                .chain(brush.map(|surface| surface.hit.distance))
                .min_by(f64::total_cmp);
            if let Some(distance) = nearest {
                hits.push(Hit {
                    object: ObjectId::Entity(owner.id),
                    solid: None,
                    side: None,
                    distance,
                    point: ray.origin + ray.direction * distance,
                });
            }
        }
        InstanceHits {
            hits,
            terrain: (!ready.terrain_normals.is_empty() && !self.baked_surfaces_visible())
                .then(|| ready.terrain_normals.clone()),
        }
    }

    pub fn framing_bounds_in(
        &self,
        document: &Document,
        ids: &[ObjectId],
        enabled: Option<bool>,
    ) -> Option<(DVec3, DVec3)> {
        self.framing_bounds_with_rope_preview(document, ids, enabled, None)
    }

    pub(crate) fn framing_bounds_with_rope_preview(
        &self,
        document: &Document,
        ids: &[ObjectId],
        enabled: Option<bool>,
        rope_preview: Option<bool>,
    ) -> Option<(DVec3, DVec3)> {
        if ids.is_empty() {
            return None;
        }
        let enabled = enabled.unwrap_or(self.view.instance_contents);
        let bounds = self.presentation_bounds_for(document, rope_preview, enabled);
        let ordinary = super::models::combined_bounds(document, ids, &bounds);
        if !enabled
            || self.instance_contents_suppression().is_some()
            || !std::ptr::eq(document, &self.document)
        {
            return ordinary;
        }
        if let Some(ready) = self.current_instance_contents()
            && ready.point_budget.models > 0
            && self.prepare_instance_models(ready).result.is_err()
        {
            return ordinary;
        }
        let contents = self
            .current_instance_contents()
            .into_iter()
            .flat_map(|ready| &ready.owners)
            .filter(|owner| {
                ids.contains(&ObjectId::Entity(owner.id)) && self.instance_owner_visible(owner)
            })
            .filter_map(|owner| {
                self.instance_owner_bounds(owner)
                    .map(|bounds| (bounds[0], bounds[1]))
            });
        map_core::query::union(ordinary.into_iter().chain(contents))
    }

    pub fn frame_instance_contents(
        &mut self,
        actor: Actor,
        token: u64,
        ids: &[ObjectId],
        aspect: f32,
    ) -> Result<Value, String> {
        self.preflight_instance_contents();
        if token != self.instance_contents.serial {
            return Err("Instance contents snapshot token is expired".into());
        }
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("Viewport aspect must be positive and finite".into());
        }
        if self.instance_contents_suppression().is_some() {
            return Err("Finish the active editing tool before framing instance contents".into());
        }
        let ready = self
            .current_instance_contents()
            .ok_or("Load contents before framing")?;
        if ids.iter().any(|id| {
            !ready
                .owners
                .iter()
                .any(|owner| *id == ObjectId::Entity(owner.id))
        }) {
            return Err("Frame accepts current root instance owners only".into());
        }
        if ready.point_budget.models > 0 {
            let models = self.prepare_instance_models(ready);
            if let Err(error) = &models.result {
                return Err(format!(
                    "Instance contents have no visible geometry to frame: {error}"
                ));
            }
        }
        let ropes = self.rope_preview_geometry();
        let spans = ropes
            .links
            .iter()
            .filter(|link| {
                self.view.rope_preview
                    && link.owner != link.source
                    && (ids.is_empty() || ids.contains(&ObjectId::Entity(link.owner)))
            })
            .map(render::ropes::Link::bounds);
        let bounds = map_core::query::union(
            ready
                .owners
                .iter()
                .filter(|owner| {
                    (ids.is_empty() || ids.contains(&ObjectId::Entity(owner.id)))
                        && self.instance_owner_visible(owner)
                })
                .filter_map(|owner| {
                    self.instance_owner_bounds(owner)
                        .map(|bounds| (bounds[0], bounds[1]))
                })
                .chain(spans),
        )
        .ok_or("Instance contents have no visible geometry to frame")?;
        self.try_set_camera(self.camera.frame_bounds(
            bounds.0.as_vec3(),
            bounds.1.as_vec3(),
            aspect,
        ))?;
        self.log(actor, "framed instance contents");
        self.inspect_instance_contents(0, MAX_ROWS)
    }

    pub fn retain_instance_contents_render_report(&mut self, report: Value) {
        self.instance_contents.rendered_report = report;
    }

    pub fn instance_contents_rendered_report(&self) -> Value {
        self.instance_contents.rendered_report.clone()
    }
}

impl State {
    pub(super) fn close_draft(&self) -> Option<Value> {
        let edit = self.preview.as_ref()?;
        Some(json!({"token": self.serial, "preview":edit.report()}))
    }

    pub(super) fn close_work(&self) -> serde_json::Value {
        serde_json::json!({
            "sequence": self.serial,
            "status": self.status,
            "worker_active": self.worker.busy(),
            "request": self.pending
                .as_ref()
                .map(|pending| serde_json::json!({"token": pending.token, "cancelled": pending.control.cancelled()}))
        })
    }
}
