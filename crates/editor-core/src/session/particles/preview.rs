use std::{collections::HashMap, sync::Arc};

use glam::Vec3;
use map_core::ObjectId;
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use map_core::fog::{ParentContext, fixed_parent_binding};
use render::particle_preview::{self, Asset, ControlPoint, Emitter, Scope};
use render::scene::SceneIssue;
use render::{SceneMesh, ViewOptions};
use source_formats::{
    particle::Program,
    vmf::{Entity, Vmf},
};

use super::super::model_attachments::{
    FRAME_TOLERANCE, fixed_parent_frame, validate_fixed_parent_properties,
};
use super::super::working_region::Evaluation;
use super::{Session, catalog, is_particle_entity, validate_particle_entity};

const MAX_ASSETS: usize = 32;
const MAX_REJECTIONS: usize = 64;
const MAX_BYTES: usize = 24 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<String, Arc<Asset>>,
    rejections: HashMap<String, String>,
    bytes: usize,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.rejections.clear();
        self.bytes = 0;
    }
}

pub(crate) struct Target {
    id: u32,
    source: Result<Source, String>,
}

struct Source {
    effect: String,
    origin: [f32; 3],
    launch_up: Result<Vec3, String>,
    control_point_one: Option<ControlPoint>,
}

fn launch_up(entity: &Entity) -> Result<Vec3, String> {
    let alternate_key = entity.properties.iter().any(|(key, _)| {
        key.eq_ignore_ascii_case("angle")
            || key.split_once('#').is_some_and(|(base, _)| {
                base.eq_ignore_ascii_case("angle") || base.eq_ignore_ascii_case("angles")
            })
    });
    if alternate_key || entity.properties.get_all("angles").count() > 1 {
        return Err("Particle launch direction requires one unambiguous angles property".into());
    }
    let Some(value) = entity.properties.get("angles") else {
        return Ok(Vec3::Z);
    };
    const INVALID_ANGLES: &str = "Particle launch direction needs three finite native angles";
    let mut components = value.split_ascii_whitespace();
    let mut angles = [0.0; 3];
    for angle in &mut angles {
        *angle = components
            .next()
            .and_then(|component| component.parse::<f32>().ok())
            .filter(|angle| angle.is_finite())
            .ok_or(INVALID_ANGLES)?;
    }
    if components.next().is_some() {
        return Err(INVALID_ANGLES.into());
    }
    Ok(
        map_core::query::source_angle_basis(glam::DVec3::from_array(angles.map(f64::from)))
            .z_axis
            .as_vec3(),
    )
}

fn control_point_one_binding(entity: &Entity) -> Result<Option<&str>, String> {
    let mut binding = None;
    for (key, value) in entity.properties.iter() {
        let key = key.to_ascii_lowercase();
        let Some(control_point) = key.strip_prefix("cpoint") else {
            continue;
        };
        if control_point.contains('#') {
            return Err("Particle control point bindings require unsuffixed properties".into());
        }
        if control_point == "1" {
            if binding.replace(value).is_some() {
                return Err("Control Point 1 has duplicate cpoint1 properties".into());
            }
        } else if control_point
            .strip_suffix("_parent")
            .and_then(|index| index.parse::<u8>().ok())
            .is_some_and(|index| (1..=7).contains(&index))
        {
            let value = value.trim();
            if !value.is_empty() && value.parse::<u8>() != Ok(0) {
                return Err("Particle preview requires zero control point parent indices".into());
            }
        } else if !value.is_empty() {
            return Err("Particle preview supports only Control Point 1 as a named binding".into());
        }
    }
    Ok(binding.filter(|name| !name.is_empty()))
}

fn control_point_one(
    context: &ParentContext<'_>,
    name: &str,
    check_model: &impl Fn(&Entity, &Entity, Option<&str>) -> Result<(), String>,
) -> Result<ControlPoint, String> {
    let (target, origin) = context.fixed_client_point_with_model(name, check_model)?;
    if origin.abs().max_element() > SOURCE_COORDINATE_LIMIT {
        return Err("Target needs an origin within Source map coordinates".into());
    }
    Ok(ControlPoint {
        position: origin.as_vec3(),
        up: launch_up(target)?,
    })
}

fn model_parent(
    evaluation: &Evaluation,
    child: &Entity,
    parent: &Entity,
    attachment: Option<&str>,
) -> Result<(), String> {
    if !parent.classname().is_some_and(|class| {
        class.eq_ignore_ascii_case("prop_dynamic")
            || class.eq_ignore_ascii_case("prop_dynamic_override")
    }) {
        return Err("Particle model attachments require a fixed prop_dynamic or prop_dynamic_override parent".into());
    }
    validate_fixed_parent_properties(parent)?;
    let id = ObjectId::Entity(parent.id);
    if !evaluation.objects.contains(&id) {
        return Err("Show the fixed model parent in the working view".into());
    }
    let instance = evaluation
        .models
        .instances
        .iter()
        .find(|instance| instance.id == id)
        .ok_or_else(|| {
            evaluation
                .models
                .issues
                .get(&parent.id)
                .cloned()
                .unwrap_or("Particle model parent needs an available model".into())
        })?;
    let frame = fixed_parent_frame(instance, attachment, SOURCE_COORDINATE_LIMIT)?;
    let origin = child
        .origin()
        .ok_or("Particle attachment child requires an authored origin")?;
    let local_origin = frame.inverse().transform_point3(origin);
    if !local_origin.is_finite()
        || local_origin.abs().max_element() > SOURCE_COORDINATE_LIMIT
        || frame.transform_point3(local_origin).distance(origin) > FRAME_TOLERANCE
    {
        return Err("Particle parent attachment offset exceeds Source map coordinates".into());
    }
    Ok(())
}

fn source<'a>(
    vmf: &'a Vmf,
    entity: &Entity,
    evaluation: &Evaluation,
    fixed_targets: &mut Option<Result<ParentContext<'a>, String>>,
) -> Result<Source, String> {
    validate_particle_entity(entity)?;
    let binding = control_point_one_binding(entity)?;
    if entity
        .properties
        .get("flag_as_weather")
        .is_some_and(|value| !value.trim().is_empty() && value.trim().parse::<u8>() != Ok(0))
    {
        return Err("Particle preview does not support weather sources".into());
    }
    let effect = entity
        .properties
        .get("effect_name")
        .filter(|name| !name.trim().is_empty() && name.len() <= 255)
        .ok_or("Set a literal Particle System Name")?;
    let origin = entity
        .origin()
        .filter(|origin| {
            origin.is_finite() && origin.abs().max_element() <= SOURCE_COORDINATE_LIMIT
        })
        .ok_or("Particle preview needs an origin within Source map coordinates")?;
    let parented = fixed_parent_binding(entity)?.is_some();
    let control_point_one = if parented || binding.is_some() {
        let context = fixed_targets
            .get_or_insert_with(|| ParentContext::new(vmf))
            .as_ref()
            .map_err(Clone::clone)?;
        let check_model = |child: &Entity, parent: &Entity, attachment: Option<&str>| {
            model_parent(evaluation, child, parent, attachment)
        };
        if parented {
            context.fixed_parent_chain_with_model(entity, &check_model)?;
        }
        binding
            .map(|name| {
                control_point_one(context, name, &check_model)
                    .map_err(|error| format!("Control Point 1: {error}"))
            })
            .transpose()?
    } else {
        None
    };
    Ok(Source {
        effect: effect.to_owned(),
        origin: origin.as_vec3().to_array(),
        launch_up: launch_up(entity),
        control_point_one,
    })
}

pub(in crate::session) fn targets(
    vmf: &Vmf,
    view: ViewOptions,
    evaluation: &Evaluation,
    selected: impl Fn(ObjectId) -> bool,
) -> Result<Vec<Target>, String> {
    if view.particle_preview == Scope::Off {
        return Ok(Vec::new());
    }
    if !view.particle_surfaces() {
        return Err("Particle preview requires a Textured view".into());
    }
    let mut targets = Vec::new();
    let mut fixed_targets = None;
    for entity in &vmf.entities {
        let id = ObjectId::Entity(entity.id);
        if entity.hidden
            || !is_particle_entity(entity)
            || !evaluation.objects.contains(&id)
            || view.particle_preview == Scope::Selected && !selected(id)
        {
            continue;
        }
        if targets.len() == particle_preview::MAX_ENTITIES {
            return Err(format!(
                "Particle preview supports at most {} visible sources",
                particle_preview::MAX_ENTITIES
            ));
        }
        targets.push(Target {
            id: entity.id,
            source: source(vmf, entity, evaluation, &mut fixed_targets),
        });
    }
    Ok(targets)
}

impl Session {
    fn particle_preview_asset(&mut self, name: &str) -> Result<Arc<Asset>, String> {
        let key = name.to_ascii_lowercase();
        if let Some(asset) = self.particles.previews.entries.get(&key) {
            return Ok(asset.clone());
        }
        if let Some(error) = self.particles.previews.rejections.get(&key) {
            return Err(error.clone());
        }
        if self.particles.previews.entries.len() == MAX_ASSETS {
            return Err(
                "Particle preview asset cache is full. Reload particles to clear it".into(),
            );
        }
        let asset = self.load_particle_preview(&key).and_then(|asset| {
            let bytes = asset.retained_bytes();
            if self.particles.previews.bytes + bytes > MAX_BYTES {
                return Err("Particle preview exceeds its 24 MiB asset budget".into());
            }
            self.particles.previews.bytes += bytes;
            Ok(asset)
        });
        match &asset {
            Ok(asset) => {
                self.particles.previews.entries.insert(key, asset.clone());
            }
            Err(error) if self.particles.previews.rejections.len() < MAX_REJECTIONS => {
                self.particles
                    .previews
                    .rejections
                    .insert(key, error.clone());
            }
            Err(_) => {}
        }
        asset
    }

    fn load_particle_preview(&mut self, key: &str) -> Result<Arc<Asset>, String> {
        let entry = self
            .particle_catalog()?
            .unique_entry(key)
            .map_err(catalog::LookupError::preview_message)?
            .clone();
        let data = catalog::read(
            &self.game,
            &entry.source,
            source_formats::particle::MAX_FILE_BYTES,
        )?;
        if catalog::fingerprint(&data) != entry.fingerprint {
            return Err(format!(
                "{} changed. Reload particles before previewing it",
                entry.source
            ));
        }
        let program = source_formats::particle::program(&data, &entry.definition.name)
            .map_err(|error| format!("{}: {error}", entry.source))?;
        validate_mounted_children(self.particle_catalog()?, &entry, &program)?;
        Asset::load(&self.game, &program)
    }

    pub(crate) fn append_particle_preview(
        &mut self,
        mesh: &mut SceneMesh,
        targets: Result<Vec<Target>, String>,
    ) {
        let targets = match targets {
            Ok(targets) => targets,
            Err(message) => {
                mesh.issues.push(SceneIssue::Particle {
                    entity: None,
                    message,
                });
                return;
            }
        };
        for Target { id, source } in targets {
            let emitter = source.and_then(|source| {
                self.particle_preview_asset(&source.effect)
                    .and_then(|asset| {
                        if source.control_point_one.is_some() && !asset.supports_control_point_one()
                        {
                            return Err(
                                "Particle system does not support a named Control Point 1".into()
                            );
                        }
                        let launch_up = if asset.uses_launch_orientation() {
                            source.launch_up?
                        } else {
                            Vec3::Z
                        };
                        Ok(Emitter {
                            asset,
                            origin: source.origin,
                            seed: id.max(1),
                            launch_up,
                            control_point_one: source.control_point_one,
                        })
                    })
                    .map_err(|error| format!("{}: {error}", source.effect))
            });
            match emitter {
                Ok(emitter) => mesh.particles.push(emitter),
                Err(message) => mesh.issues.push(SceneIssue::Particle {
                    entity: Some(id),
                    message,
                }),
            }
        }
    }
}

fn validate_mounted_children(
    catalog: &catalog::Catalog,
    root: &catalog::Entry,
    program: &Program,
) -> Result<(), String> {
    for child in &program.children {
        let mounted = catalog
            .unique_entry(&child.name.to_ascii_lowercase())
            .map_err(|error| format!("Child system {}: {}", child.name, error.preview_message()))?;
        if mounted.source != root.source || mounted.fingerprint != root.fingerprint {
            return Err(format!(
                "Child system {} must resolve to {}",
                child.name, root.source
            ));
        }
        validate_mounted_children(catalog, root, child)?;
    }
    Ok(())
}
