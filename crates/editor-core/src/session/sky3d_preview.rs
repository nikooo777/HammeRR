use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use compiler::{instances, sky_region};
use map_core::ObjectId;
use render::sky3d;
use serde_json::{Value, json};
use source_formats::{
    bsp::surf,
    gamefs::GameFs,
    vmf::{Entity, Vmf},
};

use super::worker::{Slot, Ticket};
use super::{Actor, Session};

mod assembly;
mod snapshot;

const MAX_CAMERAS: usize = 64;
const MAX_DIAGNOSTIC_BYTES: usize = 1024;
const MAX_PROVENANCE_ROWS: usize = 64;
const MAX_SOURCE_GUARDS: usize = 2;
const AUXILIARY_BYTES: usize = 8 * 1024 * 1024;
const MODEL_PROVENANCE_BYTES: usize = sky3d::MAX_SURFACES * 512;
const MAX_CPU_BYTES: usize = 640 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    scope: String,
    generation: u64,
    revision: u64,
    materials: u64,
    content: u64,
    visibility: u64,
    camera: u32,
    instances: Option<assembly::Settings>,
}

impl Key {
    fn capture(session: &Session, camera: u32) -> Self {
        Self {
            scope: session.buffer_review_scope.clone(),
            generation: session.document_generation,
            revision: session.document.revision(),
            materials: session.materials.generation(),
            content: session.content_epoch,
            visibility: session.working_region.serial,
            camera,
            instances: None,
        }
    }

    fn current(&self, session: &Session) -> bool {
        session.sky3d_preview.camera == Some(self.camera)
            && self.scope == session.buffer_review_scope
            && self.generation == session.document_generation
            && self.revision == session.document.revision()
            && self.materials == session.materials.generation()
            && self.content == session.content_epoch
            && self.visibility == session.working_region.serial
            && self
                .instances
                .as_ref()
                .is_none_or(|key| key.current(session))
    }

    fn json(&self) -> Value {
        json!({"generation":self.generation,"revision":self.revision,
            "material_generation":self.materials,"content_epoch":self.content,
            "visibility_revision":self.visibility,"camera_entity":format!("entity:{}",self.camera)})
    }
}

struct Pending {
    actor: Actor,
    token: u64,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) worker: Slot,
    serial: u64,
    camera: Option<u32>,
    pending: Option<Pending>,
    ready: Option<Ready>,
    status: &'static str,
    issue: Option<String>,
}

struct Ready {
    key: Key,
    scene: Arc<sky3d::Scene>,
    stats: Value,
    snapshot_bytes: usize,
    fog_defaults: Vec<&'static str>,
    fog_inert_keys: Vec<String>,
    source_guards: Vec<compiler::asset_sources::AssetSourceGuard>,
    instances: Option<instances::DependencyGuard>,
}

impl Ready {
    fn verify_source_metadata(&self, control: &compiler::Control) -> Result<(), String> {
        if let Some(instances) = &self.instances {
            instances
                .verify_metadata()
                .map_err(|error| format!("Instance source changed: {error}"))?;
        }
        for guard in &self.source_guards {
            guard
                .verify_original_metadata(control, sky_region::MAX_SKY_SOURCE_METADATA_BYTES)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

pub struct Request {
    token: u64,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
    vmf: Vmf,
    location: Option<instances::SourceLocation>,
    game: Arc<GameFs>,
    included: HashSet<ObjectId>,
    snapshot_bytes: usize,
    worker: Ticket,
}

pub struct Completed {
    token: u64,
    identity: Arc<()>,
    control: compiler::Control,
    key: Key,
    result: Result<Ready, String>,
    _worker: Ticket,
}

fn bounded(value: &str) -> String {
    map_core::entity_helpers::bounded_preview(value, MAX_DIAGNOSTIC_BYTES)
}

fn parse_camera(
    entity: &Entity,
) -> Result<(sky_region::Camera, map_core::fog::ParsedController), String> {
    Ok((
        sky_region::parse_camera(entity)?,
        map_core::fog::parse_sky_camera(entity)?,
    ))
}

fn received_origin(origin: glam::DVec3) -> glam::DVec3 {
    glam::Vec3::from_array(
        origin
            .as_vec3()
            .to_array()
            .map(map_core::fog::received_coordinate),
    )
    .as_dvec3()
}

fn camera_row(entity: Option<&Entity>, id: u32) -> Value {
    let parsed = entity
        .ok_or_else(|| format!("entity:{id}: selected sky_camera is missing"))
        .and_then(parse_camera);
    json!({"id":format!("entity:{id}"),
        "targetname":entity.and_then(|entity|entity.properties.get("targetname")).map(bounded),
        "ready":parsed.is_ok(),"origin":parsed.as_ref().ok().map(|(camera,_)|camera.origin.to_array()),
        "received_origin":parsed.as_ref().ok().map(|(camera,_)|received_origin(camera.origin).to_array()),
        "scale":parsed.as_ref().ok().map(|(camera,_)|camera.scale),
        "fog":parsed.as_ref().ok().map(|(_,fog)|super::fog::profile_report(fog.profile)),
        "fog_defaults":parsed.as_ref().ok().map(|(_,fog)|&fog.defaults),
        "fog_inert_keys":parsed.as_ref().ok().map(|(_,fog)|&fog.inert_keys),
        "issue":parsed.err().map(|error|bounded(&error))})
}

impl Request {
    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn run(self) -> Completed {
        self.run_with(Self::prepare)
    }

    fn run_with(self, prepare: impl FnOnce(&Self) -> Result<Ready, String>) -> Completed {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| prepare(&self)))
            .unwrap_or_else(|_| Err("3D sky preview worker panicked".into()));
        Completed {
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
        let assembly = assembly::Assembly::prepare(self)?;
        let vmf = assembly.vmf();
        let entity = vmf
            .entities
            .iter()
            .find(|entity| entity.id == self.key.camera)
            .ok_or("Selected sky_camera is missing from the frozen source")?;
        let fog = map_core::fog::parse_sky_camera(entity)?;
        let reservation = sky_region::admit(vmf, sky_region::Limits::default(), &self.control)?;
        let model_provenance_bytes = if vmf
            .entities
            .iter()
            .any(|entity| !entity.hidden && entity.classname() == Some("prop_static"))
        {
            MODEL_PROVENANCE_BYTES
        } else {
            0
        };
        let cpu_reservation = self
            .snapshot_bytes
            .checked_add(assembly.reservation)
            .and_then(|bytes| bytes.checked_add(reservation.cpu_reservation_bytes))
            .and_then(|bytes| bytes.checked_add(sky3d::MAX_CPU_BYTES))
            .and_then(|bytes| bytes.checked_add(AUXILIARY_BYTES))
            .and_then(|bytes| bytes.checked_add(model_provenance_bytes))
            .filter(|bytes| *bytes <= MAX_CPU_BYTES)
            .ok_or("3D sky preview exceeds its aggregate CPU allocation budget")?;
        let region = assembly.region(self)?;
        self.control.checkpoint()?;
        let mut vertices = 0usize;
        let mut indices = 0usize;
        let mut surfaces = 0usize;
        for surface in region
            .surfaces
            .iter()
            .filter(|surface| surface.flags & (surf::SKY | surf::SKY2D | surf::NODRAW) == 0)
        {
            self.control.checkpoint()?;
            vertices = vertices
                .checked_add(surface.vertices.len())
                .filter(|vertices| *vertices <= sky3d::MAX_VERTICES)
                .ok_or("3D sky preview exceeds its displayed vertex budget")?;
            let triangles = surface
                .vertices
                .len()
                .checked_sub(2)
                .ok_or("3D sky preview has an invalid clipped surface")?;
            indices = triangles
                .checked_mul(3)
                .and_then(|count| indices.checked_add(count))
                .filter(|indices| *indices <= sky3d::MAX_INDICES)
                .ok_or("3D sky preview exceeds its displayed index budget")?;
            surfaces = surfaces
                .checked_add(1)
                .filter(|surfaces| *surfaces <= sky3d::MAX_SURFACES)
                .ok_or("3D sky preview exceeds its displayed surface budget")?;
        }
        if region.source_models.len() > sky3d::MAX_SURFACES {
            return Err("3D sky preview exceeds its model provenance budget".into());
        }
        let model_ids = region
            .source_models
            .iter()
            .map(|source| source.entity)
            .collect::<BTreeSet<_>>();
        if model_ids.len() != region.source_models.len() {
            return Err("3D sky preview repeats model source entities".into());
        }
        let mut used_models = BTreeSet::new();
        for surface in region
            .surfaces
            .iter()
            .filter(|surface| surface.flags & (surf::SKY | surf::SKY2D | surf::NODRAW) == 0)
        {
            match surface.source_model {
                Some(entity) => {
                    if !surface.source_sides.is_empty() || !model_ids.contains(&entity) {
                        return Err("3D sky model surface has invalid entity provenance".into());
                    }
                    used_models.insert(entity);
                }
                None if surface.source_sides.is_empty() => {
                    return Err("3D sky surface has no source side provenance".into());
                }
                None => {}
            }
        }
        if used_models != model_ids {
            return Err("3D sky model provenance does not match displayed geometry".into());
        }
        let stats = serde_json::to_value(&region.stats).map_err(|error| error.to_string())?;
        let sources = region
            .surfaces
            .iter()
            .filter(|surface| surface.flags & (surf::SKY | surf::SKY2D | surf::NODRAW) == 0)
            .flat_map(|surface| &surface.source_sides)
            .map(|source| (source.owner, source.solid, source.side))
            .collect::<BTreeSet<_>>();
        let owners = sources
            .iter()
            .map(|(owner, _, _)| *owner)
            .chain(model_ids.iter().copied().map(ObjectId::Entity))
            .map(|id| assembly.owner(id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(crate::identity::id_string)
            .collect::<Vec<_>>();
        let model_provenance = region
            .source_models
            .iter()
            .take(MAX_PROVENANCE_ROWS)
            .map(|source| assembly.model_row(source))
            .collect::<Result<Vec<_>, _>>()?;
        let source_models_total = region.source_models.len();
        let provenance = sources
            .iter()
            .take(MAX_PROVENANCE_ROWS)
            .map(|&(owner, solid, side)| assembly.side_row(owner, solid, side))
            .collect::<Result<Vec<_>, _>>()?;
        let instance_reservation = assembly.reservation;
        let (instance_stats, instances) = assembly.into_sources();
        let camera = sky3d::Camera {
            origin: received_origin(region.origin),
            scale: f64::from(region.scale),
        };
        let mut source_guards = Vec::with_capacity(MAX_SOURCE_GUARDS);
        source_guards.extend(region.source_guard);
        let material_sources = region.material_sources;
        let surfaces = region
            .surfaces
            .into_iter()
            .filter(|surface| surface.flags & (surf::SKY | surf::SKY2D | surf::NODRAW) == 0)
            .map(|surface| sky3d::Surface {
                points: surface.vertices,
                texture_points: surface.texture_points,
                normalized_uvs: surface.normalized_uvs,
                blend_alpha: surface.blend_alpha,
                normals: surface.normals,
                model: surface.source_model.is_some(),
                normal: surface.normal,
                material: surface.material,
                texture_u: surface.texture_vectors[0].map(f64::from),
                texture_v: surface.texture_vectors[1].map(f64::from),
            })
            .collect::<Vec<_>>();
        let scene = sky3d::Scene::build_controlled_with_reader(
            camera,
            fog.profile,
            &surfaces,
            |path, maximum| {
                material_sources
                    .read_asset(&self.game, path, maximum)
                    .map(|asset| asset.map(|asset| asset.bytes().to_vec()))
                    .map_err(|error| error.to_string())
            },
            || self.control.checkpoint(),
        )?;
        self.control.checkpoint()?;
        if let Some(guard) = &instances {
            guard
                .verify(&self.control)
                .map_err(|error| format!("3D sky instance source changed: {error}"))?;
        }
        for guard in &source_guards {
            guard
                .verify_sources(&self.game, &self.control)
                .map_err(|error| format!("3D sky asset source changed: {error}"))?;
        }
        let material_guard = material_sources
            .source_guard(&self.game, &self.control)
            .map_err(|error| format!("3D sky asset source changed: {error}"))?;
        drop(material_sources);
        source_guards.push(material_guard);
        for guard in &source_guards {
            guard
                .verify_original_metadata(&self.control, sky_region::MAX_SKY_SOURCE_METADATA_BYTES)
                .map_err(|error| format!("3D sky source metadata: {error}"))?;
        }
        let stats = json!({"region":stats,"geometry":scene.stats,"cpu_reservation_bytes":cpu_reservation,
            "instances":instance_stats,"instance_reservation_bytes":instance_reservation,
            "source_owners":owners,"source_sides":provenance,"source_sides_total":sources.len(),
            "source_sides_truncated":sources.len()>MAX_PROVENANCE_ROWS,
            "source_models":model_provenance,"source_models_total":source_models_total,
            "source_models_truncated":source_models_total>MAX_PROVENANCE_ROWS,
            "model_provenance_reservation_bytes":model_provenance_bytes,"asset_source_guards":source_guards.len()});
        Ok(Ready {
            key: self.key.clone(),
            scene: Arc::new(scene),
            stats,
            snapshot_bytes: self.snapshot_bytes,
            fog_defaults: fog.defaults,
            fog_inert_keys: fog.inert_keys,
            source_guards,
            instances,
        })
    }
}

impl Session {
    pub(super) fn sky3d_fog_pass_snapshot(&self) -> String {
        format!(
            "{}:{:?}:{}:{}",
            self.sky3d_preview.serial,
            self.sky3d_preview.camera,
            self.fog_preview_settings().initial_radial_context.name(),
            self.sky3d_preview
                .camera
                .map(|id| Key::capture(self, id).json())
                .unwrap_or(Value::Null)
        )
    }

    pub(super) fn sky3d_fog_pass_source(
        &self,
    ) -> Result<(u32, map_core::fog::Profile, Value), String> {
        if !std::ptr::eq(self.render_document(), &self.document) {
            return Err("Sky fog setup requires the committed document; leave the temporary document preview first".into());
        }
        let id = self
            .sky3d_preview
            .camera
            .ok_or("Choose a sky camera before recording sky fog")?;
        if self
            .sky3d_preview
            .ready
            .as_ref()
            .is_some_and(|ready| !ready.key.current(self))
        {
            return Err(
                "The selected 3D sky source changed; prepare it again before recording Sky fog"
                    .into(),
            );
        }
        let entity = self
            .document
            .entity(id)
            .ok_or("Selected sky_camera is missing")?;
        let (_, parsed) = parse_camera(entity)?;
        let context = self.fog_preview_settings().initial_radial_context;
        let profile = context.initial_profile(parsed.profile);
        profile.validate()?;
        Ok((
            id,
            profile,
            json!({"kind":"selected_sky_camera","identity":Key::capture(self,id).json(),
            "selection_serial":self.sky3d_preview.serial,"initial_radial_context":context.name(),"initial_radial_context_label":context.label(),
            "profile":super::fog::profile_report(profile)}),
        ))
    }
    pub fn set_sky3d_preview(
        &mut self,
        enabled: bool,
        camera: Option<u32>,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        if enabled && camera.is_none() {
            return Err("Choose a sky camera first".into());
        }
        if let Some(camera) = camera {
            sky_region::camera(self.document.vmf(), camera).map_err(|error| bounded(&error))?;
            let entity = self
                .document
                .entity(camera)
                .ok_or("Selected sky_camera is missing")?;
            map_core::fog::parse_sky_camera(entity).map_err(|error| bounded(&error))?;
        }
        if self.sky3d_preview.camera != camera {
            self.retire_sky3d_preview("not_prepared", None);
            self.sky3d_preview.camera = camera;
        }
        if self.view.sky3d_preview != enabled {
            self.view.sky3d_preview = enabled;
            self.view_serial += 1;
        }
        Ok(self.sky3d_preview_state())
    }

    pub fn begin_sky3d_preview(&mut self, actor: Actor) -> Result<Request, String> {
        self.ensure_not_closing()?;
        self.preflight_sky3d_preview();
        if self.sky3d_preview.worker.busy() {
            return Err("Wait for the active 3D sky preview worker to finish".into());
        }
        let camera = self
            .sky3d_preview
            .camera
            .ok_or("Choose a sky camera first")?;
        sky_region::camera(self.document.vmf(), camera).map_err(|error| bounded(&error))?;
        if let Some(error) = &self.game_error {
            let error = format!("Game content is unavailable: {}", bounded(error));
            self.retire_sky3d_preview("failed", Some(error.clone()));
            return Err(error);
        }
        let snapshot = snapshot::capture(self.document.vmf()).and_then(|(vmf, bytes)| {
            let location = instances::requires_source(&vmf)
                .then(|| self.instance_location())
                .transpose()
                .map_err(|error| bounded(&error))?;
            Ok((vmf, bytes, location))
        });
        let (vmf, snapshot_bytes, location) = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.retire_sky3d_preview("failed", Some(error.clone()));
                return Err(error);
            }
        };
        let worker = self
            .sky3d_preview
            .worker
            .begin()
            .ok_or("Wait for the active 3D sky preview worker to finish")?;
        self.retire_sky3d_preview("loading", None);
        let token = self.sky3d_preview.serial;
        let identity = Arc::new(());
        let control = compiler::Control::default();
        let mut key = Key::capture(self, camera);
        key.instances = location.as_ref().map(|_| assembly::Settings::capture(self));
        self.sky3d_preview.pending = Some(Pending {
            actor,
            token,
            identity: identity.clone(),
            control: control.clone(),
            key: key.clone(),
        });
        self.log(actor, "preparing 3D sky preview");
        Ok(Request {
            token,
            identity,
            control,
            key,
            vmf,
            location,
            game: self.game.clone(),
            included: self.working_evaluation(&self.document).objects.clone(),
            snapshot_bytes,
            worker,
        })
    }

    pub fn finish_sky3d_preview(
        &mut self,
        actor: Actor,
        completed: Completed,
    ) -> Result<Value, String> {
        let matches = self.sky3d_preview.pending.as_ref().is_some_and(|pending| {
            pending.token == completed.token && Arc::ptr_eq(&pending.identity, &completed.identity)
        });
        if !matches {
            return Err("3D sky preview result belongs to an expired request".into());
        }
        self.sky3d_preview.pending = None;
        self.count_action(actor);
        if self.closing || !completed.key.current(self) {
            self.retire_sky3d_preview(
                "stale",
                Some("Map, camera, materials, instance settings or editor visibility changed; prepare again".into()),
            );
            return Err("3D sky preview result is stale; prepare again".into());
        }
        match completed.result {
            Ok(ready) if !completed.control.cancelled() => {
                let source_check = ready.verify_source_metadata(&completed.control);
                if let Err(error) = source_check {
                    self.retire_sky3d_preview(
                        "stale",
                        Some(bounded(&format!(
                            "3D sky source changed: {error}; prepare again"
                        ))),
                    );
                } else {
                    self.sky3d_preview.ready = Some(ready);
                    self.sky3d_preview.status = "ready";
                    self.sky3d_preview.issue = None;
                }
            }
            result => {
                self.sky3d_preview.ready = None;
                self.sky3d_preview.status = if completed.control.cancelled() {
                    "cancelled"
                } else {
                    "failed"
                };
                self.sky3d_preview.issue = Some(if completed.control.cancelled() {
                    "Preparation cancelled".into()
                } else {
                    bounded(&result.err().unwrap_or_default())
                });
            }
        }
        self.drawing.refresh();
        self.log(
            actor,
            format!("3D sky preview {}", self.sky3d_preview.status),
        );
        drop(completed._worker);
        Ok(self.sky3d_preview_state())
    }

    pub fn fail_sky3d_preview(&mut self, token: u64, error: String) -> Result<Value, String> {
        let pending = self
            .sky3d_preview
            .pending
            .as_ref()
            .filter(|pending| pending.token == token)
            .ok_or("3D sky preview request token is expired")?;
        let (actor, current) = (pending.actor, pending.key.current(self));
        self.count_action(actor);
        self.retire_sky3d_preview(
            if current { "failed" } else { "stale" },
            Some(bounded(&error)),
        );
        Ok(self.sky3d_preview_state())
    }

    /// `shown` is the preparation that a window offers to cancel.
    pub fn cancel_sky3d_preview(&mut self, shown: Option<u64>) -> Result<Value, String> {
        self.ensure_not_closing()?;
        let preview = &self.sky3d_preview;
        if shown.is_some_and(|shown| shown != preview.serial) {
            return Err("The preparation changed meanwhile. Check it, then cancel again".into());
        }
        let is_cancelled =
            preview.pending.is_none() && preview.ready.is_none() && preview.status == "cancelled";
        if is_cancelled {
            return Ok(self.sky3d_preview_state());
        }
        if let Some(pending) = &self.sky3d_preview.pending {
            pending.control.cancel()?;
        }
        self.sky3d_preview.ready = None;
        self.sky3d_preview.status = "cancelled";
        self.sky3d_preview.issue = Some("Preparation cancelled".into());
        self.drawing.refresh();
        Ok(self.sky3d_preview_state())
    }

    pub fn preflight_sky3d_preview(&mut self) -> bool {
        let stale = self
            .sky3d_preview
            .pending
            .as_ref()
            .is_some_and(|pending| !pending.key.current(self))
            || self
                .sky3d_preview
                .ready
                .as_ref()
                .is_some_and(|ready| !ready.key.current(self));
        if stale {
            self.retire_sky3d_preview(
                "stale",
                Some("Map, camera, materials, instance settings or editor visibility changed; prepare again".into()),
            );
            return true;
        }
        let source_issue = self.sky3d_preview.ready.as_ref().and_then(|ready| {
            ready
                .verify_source_metadata(&compiler::Control::default())
                .err()
        });
        if let Some(error) = source_issue {
            self.retire_sky3d_preview(
                "stale",
                Some(bounded(&format!(
                    "3D sky source changed: {error}; prepare again"
                ))),
            );
            return true;
        }
        if self.sky3d_preview.pending.is_some() && !self.sky3d_preview.worker.busy() {
            self.retire_sky3d_preview(
                "cancelled",
                Some("3D sky preview request was dropped before completion".into()),
            );
            return true;
        }
        false
    }

    pub(super) fn sky3d_preview_scene(&mut self) -> Option<Arc<sky3d::Scene>> {
        self.preflight_sky3d_preview();
        self.sky3d_preview
            .ready
            .as_ref()
            .map(|ready| ready.scene.clone())
    }

    pub fn sky3d_preview_state(&mut self) -> Value {
        self.sky3d_preview_state_for(self.view(), self.camera())
    }

    fn sky3d_fog_report(
        &mut self,
        view: render::ViewOptions,
        camera: render::Camera,
    ) -> Result<Value, String> {
        let context = view.sky_fog_initial_radial_context;
        let prepared = self.sky3d_preview.ready.is_some();
        let (raw, sky_camera, defaults, inert_keys) = if let Some(ready) = &self.sky3d_preview.ready
        {
            (
                ready.scene.fog,
                ready.scene.camera,
                json!(ready.fog_defaults),
                json!(ready.fog_inert_keys),
            )
        } else if let Some(id) = self.sky3d_preview.camera {
            let entity = self
                .document
                .entity(id)
                .ok_or("Selected sky_camera is missing")?;
            let (camera, fog) = parse_camera(entity)?;
            (
                fog.profile,
                sky3d::Camera {
                    origin: received_origin(camera.origin),
                    scale: f64::from(camera.scale),
                },
                json!(fog.defaults),
                json!(fog.inert_keys),
            )
        } else {
            return Ok(
                json!({"ready":false,"applied":false,"initial_radial_context":context.name(),"suppression_reason":"no_camera"}),
            );
        };
        let initial = context.initial_profile(raw);
        let fog = render::fog::sky_view(raw, sky_camera.scale as f32, context)?;
        let miniature = (camera.projection == render::Projection::Perspective)
            .then(|| sky_camera.transform(&camera))
            .transpose()?;
        let sky = view.sky_for_camera(&camera);
        let requested = sky.miniature && raw.enabled;
        let colors_active = requested && fog.max_density() > 0.0;
        let compatibility = if prepared && colors_active && sky.background {
            self.skybox_preview_for(view)
                .map(|sky| sky.fog_compatibility())
                .transpose()
        } else {
            Ok(None)
        };
        let issue = compatibility.err();
        Ok(
            json!({"ready":prepared && issue.is_none(),"enabled":raw.enabled,"requested":requested,
            "applied":prepared && colors_active && issue.is_none(),"issue":issue,
            "initial_radial_context":context.name(),"authored":super::fog::profile_report(raw),
            "initial":super::fog::profile_report(initial),"effective":super::fog::profile_report(fog.controller_profile().ok_or("Sky fog invariant failed: controller profile is absent")?),
            "scale":sky_camera.scale,"received_origin":sky_camera.origin.to_array(),
            "coordinate_policy":"Native SPROP_COORD float32 conversion with a 1/32 grid, 14-bit integer wrapping and canonical positive zero; raw source origin and direction remain inspectable.",
            "color_linear":miniature.map(|camera|fog.color_for_camera(&camera)),
            "defaults":defaults,"inert_keys":inert_keys,
            "policy":"Static selected sky_camera fog applies automatically with a ready enabled 3D sky preview in Textured perspective, independently of world Fog preview, controller, water and timeline. Current initial radial context applies before ranges are divided by sky scale once. Standard Sky backgrounds remain unchanged; combined UnlitGeneric backgrounds require explicit nofog. No sky farz, controller inputs or HDR fog display."}),
        )
    }

    pub fn sky3d_preview_state_for(
        &mut self,
        view: render::ViewOptions,
        camera: render::Camera,
    ) -> Value {
        self.preflight_sky3d_preview();
        let selected = self.sky3d_preview.camera.map(|id| {
            self.document
                .entity(id)
                .ok_or_else(|| format!("entity:{id}: selected sky_camera is missing"))
                .and_then(parse_camera)
        });
        let fog = self.sky3d_fog_report(view, camera);
        let fog_issue = fog.as_ref().err().cloned().or_else(|| {
            fog.as_ref()
                .ok()
                .and_then(|fog| fog["issue"].as_str().map(str::to_owned))
        });
        let issue = selected
            .as_ref()
            .and_then(|camera| camera.as_ref().err().map(|error| bounded(error)))
            .or_else(|| self.sky3d_preview.issue.clone())
            .or_else(|| fog_issue.clone());
        let ready = self.sky3d_preview.ready.as_ref();
        let suppression = if !view.sky3d_preview {
            Some("disabled")
        } else if !view.sky_for_camera(&camera).miniature {
            Some("unsupported_view")
        } else if ready.is_none() {
            Some("not_prepared")
        } else if fog_issue.is_some() {
            Some("unsupported_sky_fog")
        } else {
            None
        };
        let mut cameras = self.document.vmf().entities.iter().filter(|entity| {
            entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case("sky_camera"))
        });
        let rows = cameras
            .by_ref()
            .take(MAX_CAMERAS)
            .map(|entity| camera_row(Some(entity), entity.id))
            .collect::<Vec<_>>();
        let cameras_truncated = cameras.next().is_some();
        let status = if self.sky3d_preview.status.is_empty() {
            "not_prepared"
        } else {
            self.sky3d_preview.status
        };
        let summary = issue.clone().unwrap_or_else(|| {
            match status {
                "ready" if !view.sky3d_preview => "Ready. Turn it on to see it",
                "ready" if !view.sky_for_camera(&camera).miniature => {
                    "Ready. Choose Perspective and Textured to see it"
                }
                "ready" => "Shown in the textured 3D view",
                "loading" => "Preparing the 3D sky…",
                "cancelled" => "Preparation cancelled",
                "stale" => "The sky room changed. Prepare it again",
                "failed" => "Preparation failed",
                _ if self.sky3d_preview.camera.is_none() => "Choose a sky camera",
                _ => "Prepare the 3D sky to see it",
            }
            .into()
        });
        let pending = self.sky3d_preview.pending.as_ref();
        json!({"snapshot":format!("{}:{}:{}:{}:{}:{}",self.document_generation,self.document.revision(),self.materials.generation(),self.content_epoch,self.working_region.serial,self.sky3d_preview.serial),
            "token":self.sky3d_preview.serial,"enabled":self.view.sky3d_preview,
            "requested":view.sky3d_preview,
            "camera_entity":self.sky3d_preview.camera.map(|id|format!("entity:{id}")),
            "selected_camera":self.sky3d_preview.camera.map(|id|camera_row(self.document.entity(id),id)),
            "cameras":rows,"cameras_truncated":cameras_truncated,"status":status,
            "ready":ready.is_some() && fog_issue.is_none(),"prepared":ready.is_some(),"loading":pending.is_some(),"worker_active":self.sky3d_preview.worker.busy(),
            "active":suppression.is_none(),"eligible":suppression.is_none(),"suppression_reason":suppression,
            "cancellable":pending.is_some_and(|pending|!pending.control.cancelled()),
            "stage":pending.map(|pending|pending.control.progress().stage.name()),
            "source":ready.map(|ready|ready.key.json()),"stats":ready.map(|ready|&ready.stats),
            "snapshot_bytes":ready.map(|ready|ready.snapshot_bytes),"issue":issue,"summary":summary,
            "fog":fog.unwrap_or_else(|error|json!({"ready":false,"applied":false,"issue":bounded(&error)})),
            "diagnostics":issue.as_ref().map(|issue|vec![json!({"level":"error","message":bounded(issue)})]).unwrap_or_default(),
            "limits":{"region":sky_region::Limits::default(),
            "instances":{
                "references":instances::MAX_INSTANCES,"files":instances::MAX_FILES,
                "file_bytes":instances::MAX_FILE_BYTES,"total_bytes":instances::MAX_TOTAL_BYTES,
                "parent_bytes":instances::MAX_PARENT_BYTES,"expansion_depth":instances::MAX_EXPANSION_DEPTH,
                "objects":instances::MAX_OBJECTS,"sides":instances::MAX_SIDES,"occurrence_bytes":instances::MAX_OCCURRENCE_BYTES,
                "policy":"Save the parent VMF first. Preparation expands saved children using the loaded entity definitions, child regions and compiler placement rules. The outer reference controls display visibility after topology. Prepared geometry is independent of the Instance contents overlay. Changes to the parent file, saved children, definitions or brush texture shadow setting require fresh preparation."
            },
            "asset_sources":{
                "raw_bytes":sky_region::MAX_SKY_SOURCE_BYTES,"logical_paths":sky_region::MAX_SKY_LOGICAL_PATHS,
                "physical_paths":sky_region::MAX_SKY_PHYSICAL_PATHS,"lookup_rows":sky_region::MAX_SKY_LOOKUP_ROWS,
                "path_bytes":sky_region::MAX_SKY_SOURCE_PATH_BYTES,"trace_bytes":sky_region::MAX_SKY_SOURCE_TRACE_BYTES,
                "metadata_bytes":sky_region::MAX_SKY_SOURCE_METADATA_BYTES,
                "cpu_reservation_bytes":sky_region::SKY_SOURCE_CPU_RESERVATION_BYTES,"guards":MAX_SOURCE_GUARDS,
                "policy":"Map material semantics and renderer VMT/Patch/VTF reads share one original capture. Model sources and instance dependencies retain separate guards. Original file and lookup changes retire readiness. Refresh the content catalogue explicitly."
            },
            "terrain_blend":{
                "profile":"Opaque WorldVertexTransition with two static LDR textures, shared BASE UVs, repeat sampling and identity transforms.",
                "alpha":"Authored vertex alpha normalized to 0–1 and interpolated at clipping boundaries."
            },
            "flat_translucent":{
                "scope":"Flat world/func_detail surfaces and supported fixed models. Terrain stays opaque.",
                "profile":"Single-base LightmappedGeneric, UnlitGeneric or model VertexLitGeneric with $translucent 1 and texture alpha. No alpha test, modulation or additive coverage.",
                "patches":true,
                "sort":"Stable back-to-front batch AABB center depth in miniature coordinates. Intersecting or cyclic surfaces can blend in the wrong order.",
                "passes":"Opaque and cutout first. Translucent surfaces test depth without writing it. The composite uses premultiplied alpha.",
                "fog_exposure":"Fog before blending and HDR exposure after linear composition.",
                "source_policy":"Original consumed VMT/VTF and lookup changes retire readiness. Refresh the content catalogue explicitly."
            },
            "flat_cutout":{
                "scope":"Flat world/func_detail surfaces and supported fixed models. Terrain stays opaque.",
                "profile":"Single-base LightmappedGeneric, UnlitGeneric or model VertexLitGeneric with $alphatest 1.",
                "patches":true,"translucency":false,
                "reference_policy":"The shader threshold uses the native reference byte divided by 255, including the default for a received zero.",
                "source_policy":"Consumed original material, texture and lookup changes retire readiness. Refresh the content catalogue explicitly."
            },
            "static_prop_exclusion":{
                "profile":"Fixed unit-scale prop_static with one bone and supported VertexLitGeneric materials. Body 0 selects the first variant of each bodygroup.",
                "bounds":"All validated draw LODs contribute to the conservative envelope. When needed, the preview clips LOD 0 triangles to the selected camera leaves.",
                "source_bytes":sky_region::MAX_PROP_SOURCE_BYTES,"parse_bytes":sky_region::MAX_PROP_PARSE_BYTES,
                "metadata_bytes":sky_region::MAX_PROP_SOURCE_METADATA_BYTES,"vertices":sky_region::MAX_PROP_VERTICES,
                "work":sky_region::MAX_PROP_WORK,"material_file_bytes":sky_region::MAX_PROP_MATERIAL_BYTES,
                "logical_paths":sky_region::MAX_PROP_LOGICAL_PATHS,"physical_paths":sky_region::MAX_PROP_PHYSICAL_PATHS,
                "lookup_rows":sky_region::MAX_PROP_LOOKUP_ROWS,"cpu_reservation_bytes":sky_region::PROP_CPU_RESERVATION_BYTES
            },"material_semantics":{"file_bytes":compiler::materials::MAX_GEOMETRY_MATERIAL_BYTES,"total_bytes":compiler::materials::MAX_GEOMETRY_MATERIAL_TOTAL_BYTES,"reads":compiler::materials::MAX_GEOMETRY_MATERIAL_READS,"allocation_bytes":compiler::materials::MAX_GEOMETRY_MATERIAL_ALLOCATION_BYTES},"render":{"vertices":sky3d::MAX_VERTICES,"indices":sky3d::MAX_INDICES,"surfaces":sky3d::MAX_SURFACES,"materials":sky3d::MAX_MATERIALS,"cpu_bytes":sky3d::MAX_CPU_BYTES,"gpu_bytes":sky3d::MAX_GPU_BYTES,"gpu_asset_bytes":sky3d::MAX_GPU_ASSET_BYTES,"gpu_upload_bytes":sky3d::MAX_GPU_UPLOAD_BYTES,"target_bytes":sky3d::MAX_TARGET_BYTES,"target_dimension":sky3d::MAX_TARGET_DIMENSION},"cpu_bytes":MAX_CPU_BYTES,"auxiliary_bytes":AUXILIARY_BYTES,"snapshot_bytes":snapshot::MAX_BYTES,"snapshot_items":snapshot::MAX_ITEMS,"snapshot_depth":snapshot::MAX_DEPTH,"camera_rows":MAX_CAMERAS,"provenance_rows":MAX_PROVENANCE_ROWS,"model_provenance_rows":MAX_PROVENANCE_ROWS,"model_provenance_records":sky3d::MAX_SURFACES,"model_provenance_bytes":MODEL_PROVENANCE_BYTES,"active_workers":1,"cached_snapshots":1},
            "policy":"Choose a root sky_camera in a sealed component. Preparation expands saved instances before finding the component, then filters display geometry by editor visibility. Terrain uses authored fine triangles, BASE UVs and smooth normals. Fixed prop_static meshes use LOD 0, model UVs and transformed normals. Both clip to the selected leaves. Terrain stays opaque. Flat brushes and supported models can use cutouts or texture-alpha translucency. Opaque brushes must seal the component. Translucent batches sort by center depth, so intersecting surfaces may blend incorrectly. Static camera fog precedes blending and HDR exposure follows linear composition. Water, portals and runtime effects inside the component are unsupported. Changes to consumed sources or winning lookup paths require fresh preparation. This preview leaves picking, selection, history and the editor camera unchanged. Independent 2D sky backgrounds must support the combined fog settings. Native LOD, lighting and area visibility can differ."})
    }

    fn retire_sky3d_preview(&mut self, status: &'static str, issue: Option<String>) {
        self.retire_sky3d_preview_work(status, issue);
        self.drawing.refresh();
    }

    fn retire_sky3d_preview_work(&mut self, status: &'static str, issue: Option<String>) {
        if let Some(pending) = self.sky3d_preview.pending.take() {
            let _ = pending.control.cancel();
        }
        self.sky3d_preview.serial = self.sky3d_preview.serial.wrapping_add(1);
        self.sky3d_preview.ready = None;
        self.sky3d_preview.status = status;
        self.sky3d_preview.issue = issue;
    }

    pub(super) fn reset_sky3d_preview(&mut self) {
        self.retire_sky3d_preview("not_prepared", None);
        self.sky3d_preview.camera = None;
        self.view.sky3d_preview = false;
    }

    pub(super) fn shutdown_sky3d_preview(&mut self) {
        if self.sky3d_preview.pending.is_some() || self.sky3d_preview.ready.is_some() {
            self.retire_sky3d_preview_work("cancelled", Some("The editor is closing".into()));
        }
    }
}

impl State {
    pub(super) fn close_work(&self) -> Value {
        json!({"sequence":self.serial,"status":self.status,"worker_active":self.worker.busy(),
            "request":self.pending.as_ref().map(|pending|json!({"token":pending.token,"cancelled":pending.control.cancelled()}))})
    }
}
