use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glam::{DAffine3, DVec3, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use map_core::fog::{ParentContext, fixed_parent_binding};
use map_core::{Document, ObjectId};
use render::particle_preview::{
    self, Asset, ControlPoint, Emitter, MAX_NAMED_CONTROL_POINTS, Motion, Scope,
};
use render::scene::SceneIssue;
use render::{SceneMesh, ViewOptions, models::Instance};
use source_formats::{
    gamefs::GameFs,
    particle::Program,
    vmf::{Entity, Vmf, parse_vec3},
};

use super::super::model_attachments::{
    FRAME_TOLERANCE, fixed_parent_frame, parent_model_sequence, unique_property,
};
use super::super::working_region::Evaluation;
use super::{Session, catalog, is_particle_entity, validate_particle_entity};

mod animated;
mod rotation;
mod track;

const MAX_ASSETS: usize = 32;
const MAX_REJECTIONS: usize = 64;
const MAX_BYTES: usize = 24 * 1024 * 1024;
const MAX_LIGHTING_WORK: usize = 1_000_000;

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<String, Arc<Asset>>,
    rejections: HashMap<String, String>,
    bytes: usize,
    animations: RefCell<animated::Cache>,
    animation_hint: RefCell<Option<(AnimationHint, bool)>>,
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.rejections.clear();
        self.bytes = 0;
        *self.animations.get_mut() = animated::Cache::default();
        self.animation_hint.get_mut().take();
    }
}

#[derive(Default)]
pub(in crate::session) struct Plan {
    targets: Vec<Target>,
    pub(in crate::session) models: HashMap<ObjectId, Instance>,
}

pub(crate) struct Target {
    id: u32,
    source: Result<Source, String>,
}

struct Source {
    effect: String,
    origin: Vec3,
    launch_angles: Result<Vec3, String>,
    motion: Option<Motion>,
    control_points: Vec<ControlPoint>,
}

struct ParentModels<'a> {
    document: &'a Document,
    game: &'a GameFs,
    evaluation: &'a Evaluation,
    view: ViewOptions,
    epoch: u64,
    clips: &'a mut animated::Cache,
    motions: HashMap<u32, Result<Motion, String>>,
    animated: HashMap<ObjectId, Result<(animated::Parent, Instance), String>>,
    bound_this_source: HashSet<ObjectId>,
}

impl ParentModels<'_> {
    fn validate(
        &mut self,
        context: &ParentContext<'_>,
        child: &Entity,
        parent: &Entity,
        attachment: Option<&str>,
        direct: bool,
    ) -> Result<Option<Motion>, String> {
        let class = parent.classname().unwrap_or_default();
        let rotating = class.eq_ignore_ascii_case("func_rotating");
        if !rotating
            && !class.eq_ignore_ascii_case("func_tracktrain")
            && !class.eq_ignore_ascii_case("func_train")
        {
            let instance = parent_instance(self.evaluation, parent)?;
            let Some(sequence) = parent_model_sequence(parent)? else {
                let frame = fixed_parent_frame(instance, attachment, SOURCE_COORDINATE_LIMIT)?;
                checked_parent_offset(frame, child)?;
                return Ok(None);
            };
            if !class.eq_ignore_ascii_case("prop_dynamic_override") {
                return Err("Animated particle parents require prop_dynamic_override".into());
            }
            let attachment = attachment
                .filter(|_| direct)
                .ok_or("Animated particle parents need a direct name,attachment binding")?;
            if !self.view.authored_models {
                return Err(
                    "Turn on Authored models to preview an animated particle parent".into(),
                );
            }
            let id = ObjectId::Entity(parent.id);
            let (animated, _) = self
                .animated
                .entry(id)
                .or_insert_with(|| {
                    let animated = animated::Parent::resolve(
                        self.clips, self.game, self.epoch, parent, instance, sequence,
                    )?;
                    let posed = animated.at(self.view.particle_time)?;
                    Ok((animated, posed))
                })
                .as_ref()
                .map_err(Clone::clone)?;
            let motion = Motion::Model(animated.attached_motion(child, attachment)?);
            let origin = child
                .origin()
                .ok_or("Particle source needs an authored origin")?;
            motion.validate(origin.as_vec3())?;
            self.bound_this_source.insert(id);
            return Ok(Some(motion));
        }
        if !direct || attachment.is_some() {
            return Err(
                "A moving brush must be the direct Parent, without an attachment name".into(),
            );
        }
        if !self
            .evaluation
            .objects
            .contains(&ObjectId::Entity(parent.id))
        {
            return Err("Show the moving parent in the working view".into());
        }
        let motion = self
            .motions
            .entry(parent.id)
            .or_insert_with(|| {
                if rotating {
                    rotation::resolve(self.game, parent, self.view.tool_textures)
                        .map(Motion::Rotation)
                } else {
                    track::resolve(
                        self.document,
                        context,
                        self.evaluation,
                        self.game,
                        parent,
                        self.view.tool_textures,
                    )
                    .map(Motion::Track)
                }
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let origin = child
            .origin()
            .ok_or("Particle attachment child requires an authored origin")?;
        motion.validate(origin.as_vec3())?;
        Ok(Some(motion.clone()))
    }
}

fn require_rest_pose(entity: &Entity) -> Result<(), String> {
    let angles = unique_property(entity, "angles")?;
    let angle = unique_property(entity, "angle")?;
    if (angles.is_some() && angle.is_some())
        || map_core::query::point_entity_angles(entity) != Some(DVec3::ZERO)
    {
        return Err("Moving parents require an authored starting angle of zero".into());
    }
    for key in ["velocity", "basevelocity", "avelocity"] {
        if unique_property(entity, key)?.is_some_and(|value| parse_vec3(value) != Some(DVec3::ZERO))
        {
            return Err(format!("Moving parents require zero initial {key}"));
        }
    }
    Ok(())
}

fn launch_angles(entity: &Entity) -> Result<Vec3, String> {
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
        return Ok(Vec3::ZERO);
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
    Ok(Vec3::from_array(angles))
}

fn launch_up(angles: Vec3) -> Vec3 {
    map_core::query::source_angle_basis(angles.as_dvec3())
        .z_axis
        .as_vec3()
}

fn control_point_bindings(entity: &Entity) -> Result<Vec<(&str, u8)>, String> {
    let mut names = [None; MAX_NAMED_CONTROL_POINTS];
    let mut parents = [None; MAX_NAMED_CONTROL_POINTS];
    for (key, value) in entity.properties.iter() {
        let key = key.to_ascii_lowercase();
        let Some(point) = key.strip_prefix("cpoint") else {
            continue;
        };
        if point.contains('#') {
            return Err("Particle control point bindings require unsuffixed properties".into());
        }
        let (digits, parent) = point
            .strip_suffix("_parent")
            .map_or((point, false), |digits| (digits, true));
        let index = digits.parse::<usize>().ok().filter(|number| {
            !digits.starts_with('0')
                && digits.bytes().all(|digit| digit.is_ascii_digit())
                && (1..=MAX_NAMED_CONTROL_POINTS).contains(number)
        });
        let Some(index) = index else {
            if value.is_empty() {
                continue;
            }
            return Err(format!(
                "Particle preview permits only Control Points 1–{MAX_NAMED_CONTROL_POINTS}"
            ));
        };
        let replaced = if parent {
            let parent = value.trim();
            let parent = if parent.is_empty() {
                0
            } else {
                parent.parse::<u8>().map_err(|_| {
                    format!("Control Point {index} needs a nonnegative integer parent index")
                })?
            };
            parents[index - 1].replace(parent).is_some()
        } else {
            names[index - 1].replace(value).is_some()
        };
        if replaced {
            return Err(format!(
                "Control Point {index} has duplicate {key} properties"
            ));
        }
    }
    let highest = names
        .iter()
        .rposition(|name| name.is_some_and(|name| !name.is_empty()));
    let mut bindings = Vec::new();
    for (index, (name, parent)) in names.into_iter().zip(parents).enumerate() {
        let parent = parent.unwrap_or(0);
        if highest.is_some_and(|last| index <= last) {
            let name = name.filter(|value| !value.is_empty()).ok_or_else(|| {
                format!(
                    "Set Control Point {} before adding higher points",
                    index + 1
                )
            })?;
            bindings.push((name, parent));
        } else if parent != 0 {
            return Err(format!(
                "Control Point {} needs a target before setting its parent index",
                index + 1
            ));
        }
    }
    Ok(bindings)
}

fn control_point(
    context: &ParentContext<'_>,
    name: &str,
    parent: u8,
    models: &mut ParentModels<'_>,
) -> Result<ControlPoint, String> {
    let mut motion = None;
    let (target, origin) =
        context.client_point_with(name, &mut |child, parent, attachment, direct| {
            motion = models.validate(context, child, parent, attachment, direct)?;
            Ok(())
        })?;
    if origin.abs().max_element() > SOURCE_COORDINATE_LIMIT {
        return Err("Target needs an origin within Source map coordinates".into());
    }
    Ok(ControlPoint {
        position: origin.as_vec3(),
        up: launch_up(launch_angles(target)?),
        motion,
        parent,
    })
}

fn parent_instance<'a>(
    evaluation: &'a Evaluation,
    parent: &Entity,
) -> Result<&'a Instance, String> {
    if !parent.classname().is_some_and(|class| {
        class.eq_ignore_ascii_case("prop_dynamic")
            || class.eq_ignore_ascii_case("prop_dynamic_override")
    }) {
        return Err(
            "Particle attachments require a prop_dynamic or prop_dynamic_override parent".into(),
        );
    }
    let id = ObjectId::Entity(parent.id);
    if !evaluation.objects.contains(&id) {
        return Err("Show the model parent in the working view".into());
    }
    evaluation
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
        })
}

fn checked_parent_offset(frame: DAffine3, child: &Entity) -> Result<(), String> {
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
    models: &mut ParentModels<'_>,
    fixed_targets: &mut Option<Result<ParentContext<'a>, String>>,
) -> Result<Source, String> {
    validate_particle_entity(entity)?;
    let bindings = control_point_bindings(entity)?;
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
    let mut motion = None;
    let control_points = if parented || !bindings.is_empty() {
        let context = fixed_targets
            .get_or_insert_with(|| ParentContext::new(vmf))
            .as_ref()
            .map_err(Clone::clone)?;
        if parented {
            context.parent_chain_with(entity, &mut |child, parent, attachment, direct| {
                motion = models.validate(context, child, parent, attachment, direct)?;
                Ok(())
            })?;
        }
        bindings
            .into_iter()
            .enumerate()
            .map(|(index, (name, parent))| {
                control_point(context, name, parent, models)
                    .map_err(|error| format!("Control Point {}: {error}", index + 1))
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };
    Ok(Source {
        effect: effect.to_owned(),
        origin: origin.as_vec3(),
        launch_angles: launch_angles(entity),
        motion,
        control_points,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AnimationHint {
    document: usize,
    revision: u64,
    scene: u64,
    scope: Scope,
}

impl Session {
    pub(in crate::session) fn may_animate_particle_models(
        &self,
        document: &Document,
        view: ViewOptions,
    ) -> bool {
        if view.particle_preview == Scope::Off || !view.authored_models || !view.particle_surfaces()
        {
            return false;
        }
        let hint = AnimationHint {
            document: std::ptr::from_ref(document) as usize,
            revision: document.revision(),
            scene: self.scene_serial(),
            scope: view.particle_preview,
        };
        if let Some((previous, animated)) = *self.particles.previews.animation_hint.borrow()
            && previous == hint
        {
            return animated;
        }

        let entities = &document.vmf().entities;
        let animated_names = entities
            .iter()
            .filter(|entity| {
                !entity.hidden
                    && entity
                        .classname()
                        .is_some_and(|class| class.eq_ignore_ascii_case("prop_dynamic_override"))
                    && entity
                        .properties
                        .get("DefaultAnim")
                        .is_some_and(|name| !name.is_empty())
            })
            .filter_map(|entity| entity.properties.get("targetname"))
            .map(str::to_ascii_lowercase)
            .collect::<HashSet<_>>();
        let has_animated_parent = |entity: &Entity| {
            entity
                .properties
                .get("parentname")
                .and_then(|name| name.split_once(','))
                .is_some_and(|(name, _)| animated_names.contains(&name.to_ascii_lowercase()))
        };
        let mut animated = false;
        if !animated_names.is_empty() {
            let selected =
                (view.particle_preview == Scope::Selected).then(|| self.displayed_selection().0);
            let mut named_points = HashSet::new();
            for source in entities.iter().filter(|entity| {
                !entity.hidden
                    && is_particle_entity(entity)
                    && selected
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&ObjectId::Entity(entity.id)))
            }) {
                if has_animated_parent(source) {
                    animated = true;
                    break;
                }
                if let Ok(bindings) = control_point_bindings(source) {
                    named_points.extend(
                        bindings
                            .into_iter()
                            .map(|(name, _)| name.to_ascii_lowercase()),
                    );
                }
            }
            if !animated && !named_points.is_empty() {
                animated = entities.iter().any(|entity| {
                    !entity.hidden
                        && entity
                            .classname()
                            .is_some_and(|class| class.eq_ignore_ascii_case("info_target"))
                        && entity
                            .properties
                            .get("targetname")
                            .is_some_and(|name| named_points.contains(&name.to_ascii_lowercase()))
                        && has_animated_parent(entity)
                });
            }
        }
        *self.particles.previews.animation_hint.borrow_mut() = Some((hint, animated));
        animated
    }

    pub(in crate::session) fn posed_models_for_pick(
        &self,
        document: &Document,
        view: ViewOptions,
        evaluation: &Evaluation,
    ) -> HashMap<ObjectId, Instance> {
        if self.model_animation_pose(document).is_none()
            && !self.may_animate_particle_models(document, view)
        {
            return HashMap::new();
        }
        let (selected, _) = self.displayed_selection();
        match self.prepare_model_and_particle_preview(document, view, evaluation, |id| {
            selected.contains(&id)
        }) {
            Ok(plan) => plan.models,
            Err(_) => HashMap::new(),
        }
    }

    pub(in crate::session) fn prepare_model_and_particle_preview(
        &self,
        document: &Document,
        view: ViewOptions,
        evaluation: &Evaluation,
        selected: impl Fn(ObjectId) -> bool,
    ) -> Result<Plan, String> {
        if view.particle_preview == Scope::Off {
            let mut plan = Plan::default();
            if let Some(pose) = self.model_animation_pose(document) {
                plan.models.insert(pose.id, pose.clone());
            }
            return Ok(plan);
        }
        if !view.particle_surfaces() {
            return Err("Particle preview requires a Textured view".into());
        }
        let mut clips = self.particles.previews.animations.borrow_mut();
        let mut plan = Plan::default();
        let mut fixed_targets = None;
        let mut models = ParentModels {
            document,
            game: &self.game,
            view,
            epoch: self.build_content_epoch(),
            clips: &mut clips,
            evaluation,
            motions: HashMap::new(),
            animated: HashMap::new(),
            bound_this_source: HashSet::new(),
        };
        let vmf = document.vmf();
        for entity in &vmf.entities {
            let id = ObjectId::Entity(entity.id);
            if entity.hidden
                || !is_particle_entity(entity)
                || !evaluation.objects.contains(&id)
                || view.particle_preview == Scope::Selected && !selected(id)
            {
                continue;
            }
            if plan.targets.len() == particle_preview::MAX_ENTITIES {
                return Err(format!(
                    "Particle preview supports at most {} visible sources",
                    particle_preview::MAX_ENTITIES
                ));
            }
            models.bound_this_source.clear();
            let source = source(vmf, entity, &mut models, &mut fixed_targets);
            if source.is_ok() {
                for &id in &models.bound_this_source {
                    if let Some(Ok((_, instance))) = models.animated.get(&id) {
                        plan.models.entry(id).or_insert_with(|| instance.clone());
                    }
                }
            }
            plan.targets.push(Target {
                id: entity.id,
                source,
            });
        }
        Ok(plan)
    }

    fn particle_preview_asset(&mut self, name: &str) -> Result<Arc<Asset>, String> {
        self.refresh_particle_catalog_scope()?;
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

    pub(in crate::session) fn append_particle_preview(
        &mut self,
        mesh: &mut SceneMesh,
        preview: Result<Plan, String>,
        showing_baked_surfaces: bool,
        time: f32,
    ) {
        let targets = match preview {
            Ok(plan) => plan.targets,
            Err(message) => {
                mesh.issues.push(SceneIssue::Particle {
                    entity: None,
                    message,
                });
                return;
            }
        };
        let mut lighting_work = MAX_LIGHTING_WORK;
        for Target { id, source } in targets {
            let emitter = source.and_then(|source| {
                self.particle_preview_asset(&source.effect)
                    .and_then(|asset| {
                        let up = if asset.requires_fixed_launch_basis() {
                            if source.motion.is_some() || source.launch_angles? != Vec3::ZERO {
                                return Err("This particle effect needs a fixed source with zero authored angles".into());
                            }
                            Vec3::Z
                        } else if asset.uses_launch_orientation() {
                            launch_up(source.launch_angles?)
                        } else {
                            Vec3::Z
                        };
                        let tint = if asset.uses_lighting_tint() {
                            self.baked_particle_tint(
                                showing_baked_surfaces,
                                source.origin.to_array(),
                                source.motion.is_some(),
                                &mut lighting_work,
                            )?
                        } else {
                            particle_preview::Tint::Standalone
                        };
                        let emitter = Emitter::new(
                            asset,
                            id.max(1),
                            ControlPoint {
                                position: source.origin,
                                up,
                                parent: 0,
                                motion: source.motion,
                            },
                            source.control_points,
                            tint,
                        )?;
                        emitter.validate_time(time)?;
                        Ok(emitter)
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
        mesh.particle_lighting_work_remaining = lighting_work;
    }
}

fn validate_mounted_children(
    catalog: &catalog::Catalog,
    root: &catalog::Entry,
    program: &Program,
) -> Result<(), String> {
    for child in &program.children {
        let child = &child.program;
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
