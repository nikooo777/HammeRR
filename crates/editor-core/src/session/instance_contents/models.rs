use std::collections::{BTreeMap, BTreeSet};

use compiler::instances::{OccurrencePath, StaticPropPose};
use render::models::{Instance, MAX_SCENE_INDICES, MAX_SCENE_VERTICES};

use super::lights::Source;
use super::*;

impl Source {
    fn error(&self, error: &str) -> String {
        bounded(&format!(
            "{} {} entity:{}: {error}; source {}",
            if self.is_prop { "Prop" } else { "Model" },
            self.entity
                .properties
                .get("model")
                .unwrap_or("<missing model>"),
            self.child,
            self.occurrence.label()
        ))
    }
}

pub(super) struct Geometry {
    pub instances: Vec<Instance>,
    pub sources: Vec<ModelSource>,
    pub bounds: BTreeMap<u32, [DVec3; 2]>,
    pub fallback: BTreeMap<u32, Option<String>>,
    pub vertices: usize,
    pub indices: usize,
    pub lines: usize,
    pub cpu_bytes: usize,
    pub gpu_bytes: usize,
}

#[derive(Clone)]
pub(in crate::session) struct ModelSource {
    pub owner: u32,
    pub child: u32,
    pub occurrence: Arc<OccurrencePath>,
}

impl ModelSource {
    pub(in crate::session) fn matches(&self, origin: &compiler::entity_origins::Origin) -> bool {
        matches!(origin, compiler::entity_origins::Origin::Instance { instance, file, entity, occurrence, .. }
            if self.owner == *instance && self.child == *entity && self.occurrence == *occurrence
                && self.occurrence.steps().last().is_some_and(|step|step.file == *file))
    }
}

pub(super) struct Cached {
    pub token: u64,
    pub owners: BTreeSet<u32>,
    pub result: Result<Geometry, String>,
}

impl Session {
    pub(in crate::session) fn invalidate_instance_model_preview(&mut self) {
        *self.instance_contents.models.get_mut() = None;
        self.invalidate_instance_contents_render();
    }

    pub(super) fn cached_instance_models(&self) -> Option<Arc<Cached>> {
        self.instance_contents
            .models
            .borrow()
            .as_ref()
            .filter(|cached| cached.token == self.instance_contents.serial)
            .cloned()
    }

    pub(super) fn prepare_instance_models(&self, ready: &Ready) -> Arc<Cached> {
        let owners = ready
            .owners
            .iter()
            .filter(|owner| self.instance_owner_enabled(owner))
            .map(|owner| owner.id)
            .collect::<BTreeSet<_>>();
        if let Some(cached) = self.cached_instance_models()
            && cached.owners == owners
        {
            return cached;
        }
        let result = self.build_instance_models(ready, &owners);
        let cached = Arc::new(Cached {
            token: self.instance_contents.serial,
            owners,
            result,
        });
        *self.instance_contents.models.borrow_mut() = Some(cached.clone());
        cached
    }

    fn build_instance_models(
        &self,
        ready: &Ready,
        owners: &BTreeSet<u32>,
    ) -> Result<Geometry, String> {
        ready.control.checkpoint()?;
        if let Some(guard) = &ready.dependencies {
            guard
                .verify_metadata()
                .map_err(|error| bounded(&error.to_string()))?;
        }
        let root = self.model_instances(&self.document);
        let root_vertices = root
            .instances
            .iter()
            .filter(|instance| instance.has_geometry())
            .map(|instance| instance.asset.model.vertices.len())
            .sum::<usize>();
        let root_indices = root
            .instances
            .iter()
            .flat_map(|instance| instance.asset.model.parts_for_body(instance.body))
            .map(|part| part.indices.len())
            .sum::<usize>();
        let mut geometry = Geometry {
            instances: Vec::new(),
            sources: Vec::new(),
            bounds: BTreeMap::new(),
            fallback: BTreeMap::new(),
            vertices: 0,
            indices: 0,
            lines: 0,
            cpu_bytes: ready.cpu_bytes,
            gpu_bytes: ready.gpu_bytes,
        };
        let models = ready
            .points
            .iter()
            .filter(|point| point.model && owners.contains(&point.owner));
        reserve(
            &mut geometry.instances,
            models.clone().count(),
            instances::MAX_OBJECTS,
        )?;
        let source_count = geometry.instances.capacity();
        reserve(&mut geometry.sources, source_count, instances::MAX_OBJECTS)?;
        geometry.cpu_bytes = geometry
            .cpu_bytes
            .checked_add(geometry.instances.capacity() * size_of::<Instance>() * 2)
            .and_then(|bytes| {
                bytes.checked_add(geometry.sources.capacity() * size_of::<ModelSource>() * 2)
            })
            .ok_or("Instance model allocation size overflow")?;
        if geometry.cpu_bytes > references::MAX_CPU_BYTES {
            return Err("Instance model allocation exceeds the 64 MiB CPU budget".into());
        }
        let mut assets = BTreeSet::new();
        for source in models {
            ready.control.checkpoint()?;
            let path = source
                .entity
                .properties
                .get("model")
                .ok_or_else(|| source.error("Prepared model path is missing"))?;
            let loaded = self
                .models
                .borrow_mut()
                .get_for_entity(&self.game, path, &source.entity, true)
                .and_then(|asset| {
                    asset.materials()?;
                    StaticPropPose::validate_all(
                        &source.poses,
                        asset.model.header,
                        &ready.control,
                    )?;
                    Instance::new(&source.entity, asset)
                });
            let instance = match loaded {
                Ok(instance) if instance.has_geometry() || source.is_prop => Some(instance),
                Err(error) if source.is_prop => return Err(source.error(&error)),
                fallback => {
                    let error = fallback.err().map(|message| bounded(&message));
                    geometry.cpu_bytes = geometry
                        .cpu_bytes
                        .checked_add(128 + 2 * error.as_ref().map_or(0, String::capacity))
                        .ok_or_else(|| source.error("Model diagnostic size overflow"))?;
                    geometry.fallback.insert(source.entity.id, error);
                    None
                }
            };
            let [vertices, indices, lines] =
                if let Some(instance) = instance.as_ref().filter(|model| model.has_geometry()) {
                    let indices = instance
                        .asset
                        .model
                        .parts_for_body(instance.body)
                        .map(|part| part.indices.len())
                        .sum::<usize>();
                    let lines = indices
                        .checked_mul(2)
                        .and_then(|lines| lines.checked_add(48))
                        .ok_or_else(|| source.error("Model line count overflow"))?;
                    [instance.asset.model.vertices.len(), indices, lines]
                } else {
                    render::scene::point_helper_budget(&source.entity)
                };
            geometry.vertices = geometry
                .vertices
                .checked_add(vertices)
                .ok_or_else(|| source.error("Model vertex count overflow"))?;
            geometry.indices = geometry
                .indices
                .checked_add(indices)
                .ok_or_else(|| source.error("Model index count overflow"))?;
            geometry.lines = geometry
                .lines
                .checked_add(lines)
                .ok_or_else(|| source.error("Model line count overflow"))?;
            let gpu_bytes = count_bytes(vertices, indices, lines)
                .ok_or_else(|| source.error("Model GPU size overflow"))?;
            geometry.gpu_bytes = geometry
                .gpu_bytes
                .checked_add(gpu_bytes)
                .ok_or_else(|| source.error("Model GPU size overflow"))?;
            let asset_bytes = instance
                .as_ref()
                .filter(|instance| assets.insert(Arc::as_ptr(&instance.asset) as usize))
                .map_or(0, |instance| instance.asset.geometry_bytes());
            geometry.cpu_bytes = geometry
                .cpu_bytes
                .checked_add(gpu_bytes)
                .and_then(|bytes| bytes.checked_add(asset_bytes))
                .and_then(|bytes| bytes.checked_add(size_of::<(u32, [DVec3; 2])>() + 128))
                .ok_or_else(|| source.error("Model CPU size overflow"))?;
            if !ready.point_budget.fits(
                geometry.vertices + ready.mesh.vertices.len(),
                geometry.indices + ready.mesh.indices.len(),
                geometry.lines + ready.mesh.edges.len(),
            ) || geometry.vertices + root_vertices > MAX_SCENE_VERTICES
                || geometry.indices + root_indices > MAX_SCENE_INDICES
                || geometry.gpu_bytes > references::MAX_GPU_BYTES
                || geometry.cpu_bytes > references::MAX_CPU_BYTES
            {
                return Err(source.error("Instance contents exceed the shared model/reference geometry or memory budget; ordinary scene retained"));
            }
            let (low, high) = match &instance {
                Some(instance) => instance.bounds(),
                None => source.helper_bounds()?,
            };
            geometry
                .bounds
                .entry(source.owner)
                .and_modify(|bounds| *bounds = [bounds[0].min(low), bounds[1].max(high)])
                .or_insert([low, high]);
            let Some(mut instance) = instance else {
                continue;
            };
            instance.id = ObjectId::Entity(source.owner);
            geometry.sources.push(ModelSource {
                owner: source.owner,
                child: source.child,
                occurrence: source.occurrence.clone(),
            });
            geometry.instances.push(instance);
        }
        if let Some(guard) = &ready.dependencies {
            guard
                .verify_metadata()
                .map_err(|error| bounded(&error.to_string()))?;
        }
        ready.control.checkpoint()?;
        Ok(geometry)
    }

    pub(super) fn instance_owner_bounds(&self, owner: &Owner) -> Option<[DVec3; 2]> {
        let cached = self.cached_instance_models();
        let model = cached
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok())
            .and_then(|geometry| geometry.bounds.get(&owner.id))
            .copied();
        match (owner.bounds, model) {
            (Some(a), Some(b)) => Some([a[0].min(b[0]), a[1].max(b[1])]),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn instance_models_json(&self, ready: &Ready, runtime: bool) -> Value {
        let cached = self.cached_instance_models();
        let geometry = cached
            .as_ref()
            .and_then(|cached| cached.result.as_ref().ok());
        let error = cached
            .as_ref()
            .and_then(|cached| cached.result.as_ref().err());
        let visible = ready.points.iter().filter(|prop| {
            prop.model
                && geometry.is_some_and(|g| {
                    g.bounds.contains_key(&prop.owner) && !g.fallback.contains_key(&prop.entity.id)
                })
        });
        let matches = |prop: &Source| prop.is_prop && prop.poses.is_empty() == runtime;
        let total = visible.clone().filter(|prop| matches(prop)).count();
        let rows = geometry.map(|geometry| visible
            .zip(&geometry.instances)
            .filter(|(prop, _)| matches(prop))
            .take(MAX_ROWS)
            .map(|(prop, instance)| {let (low,high)=instance.bounds();json!({
                "owner":format!("entity:{}",prop.owner),"file":prop.occurrence.steps().last().map(|step|step.file.as_str()),
                "child_entity":prop.child,"class":prop.entity.classname(),"occurrence":prop.occurrence.as_ref(),"model":instance.asset.path,
                "origin":instance.origin.to_array(),"skin":instance.skin,"body":instance.body,"has_geometry":instance.has_geometry(),
                "bounds":[low.to_array(),high.to_array()]
            })}).collect::<Vec<_>>()).unwrap_or_default();
        json!({
            "available":total > 0,
            "state":if error.is_some(){"unavailable"}else if geometry.is_some(){"ready"}else{"not_loaded"},
            "reason":if cached.is_none(){Some(PROP_PREVIEW_REASON)}else{None},"error":error,
            "models":rows,"total":total,
            "truncated":total>MAX_ROWS,
            "geometry_scope":"all_enabled_instance_models_before_working_region",
            "geometry":geometry.map(|geometry|json!({"vertices":geometry.vertices,"indices":geometry.indices,"line_vertices_bound":geometry.lines,"cpu_bytes_bound":geometry.cpu_bytes,"gpu_bytes_bound":geometry.gpu_bytes})),
            "material_policy":"authored_root_model_path","lighting_preview":true,
            "asset_currentness":"shared_model_cache_reload_models"
        })
    }
}
