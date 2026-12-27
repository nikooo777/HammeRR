use crate::identity::id_string as object_name;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use map_core::checks::{self, Fix, Issue, Location, Report, Severity};
use map_core::references::{self, BuildProblem, CompiledMap, Reference};
use map_core::surface::FaceId;
use map_core::{ObjectId, Plane};
use serde_json::{Value, json};
use source_formats::bsp;
use source_formats::fgd::ClassKind;
use source_formats::vmf::UvAxis;

use super::connections::OutputTargets;
use super::link_check::LinkCheck;
use super::{Actor, SelectMode, Session};

mod assets;
mod instances;
mod objectives;
mod props;
mod spawns;

pub(super) use props::verify_dynamic_prop_data;

const SDK_MAX_ENTITIES: usize = 8192;

fn check_source_counts(vmf: &source_formats::vmf::Vmf, report: &mut Report) {
    let entities = vmf.entities.iter().filter(|entity| !entity.hidden);
    let entity_count = entities.clone().count() + 1;
    if entity_count > SDK_MAX_ENTITIES {
        report.add(Severity::Warning, "sdk_reference_limit", &Location::default(),
            format!("{entity_count} visible entities including worldspawn exceed the Source SDK reference of {SDK_MAX_ENTITIES}. The number of live entities in CS:S depends on the game."), None);
    }
    let (brushes, sides) = vmf
        .world
        .solids
        .iter()
        .chain(entities.flat_map(|entity| &entity.solids))
        .filter(|solid| !solid.hidden)
        .fold((0, 0), |(n, sides), solid| {
            (n + 1, sides + solid.sides.len())
        });
    for (kind, count, limit) in [
        ("brushes", brushes, bsp::MAX_BRUSHES),
        ("brush sides", sides, bsp::MAX_BRUSH_SIDES),
    ] {
        if count > limit {
            report.add(Severity::Warning, "bsp_source_limit", &Location::default(),
                format!("The full map has {count} visible {kind}. CS:S accepts up to {limit} in the BSP. Compile to check the final count after geometry conversion."), None);
        }
    }
}

#[derive(Default)]
pub struct State {
    serial: u64,
    report: Option<MapReport>,
    draft: Option<FixDraft>,
}

pub struct MapReport {
    pub token: u64,
    pub generation: u64,
    pub revision: u64,
    pub definitions_revision: u64,
    material_generation: u64,
    model_generation: u64,
    sound_generation: u64,
    particle_generation: u64,
    map_version: Option<String>,
    instance_dependencies: Option<compiler::instances::DependencyGuard>,
    instance_texture_shadows: Option<bool>,
    /// If the links were checked although not all instances could be read.
    shown_instances: Option<u64>,
    source_path: Option<std::path::PathBuf>,
    pub elapsed_ms: u128,
    pub result: Report,
}

#[derive(Clone)]
pub struct FixDraft {
    pub token: u64,
    pub report: u64,
    pub issues: Vec<usize>,
    pub changes: Vec<Value>,
}

pub fn issue_json(index: usize, issue: &Issue) -> Value {
    json!({"id": index.to_string(), "code": issue.code, "severity": issue.severity.label(), "message": issue.message,
        "object": issue.location.object.map(object_name), "face": issue.location.face.map(|face| json!({"solid":face.solid,"side":face.side})),
        "property": issue.location.property, "connection": issue.location.connection, "position": issue.location.position.map(|point| point.to_array()),
        "path": issue.location.path, "hidden": issue.location.hidden, "ambiguous": issue.location.ambiguous,
        "selectable": issue.location.object.is_some() && !issue.location.ambiguous,
        "fix": issue.fix.map(|fix| match fix { Fix::ResetProjection(_) => "reset_projection", Fix::ResetLightmapScale(_) => "reset_lightmap_scale" })})
}

fn nothing_named(targets: &OutputTargets<'_>, name: &str) -> (&'static str, String) {
    let missing = targets.missing();
    let code = match missing.is_certain() {
        true => "missing_reference",
        false => "reference_unchecked",
    };
    (code, missing.message(name))
}

impl Session {
    /// A check does not count for a map that was saved after it.
    pub fn map_check_serial(&self) -> (u64, u64) {
        (self.checks.serial, self.history_save_serial)
    }
    pub fn map_check_report(&self) -> Option<&MapReport> {
        self.checks.report.as_ref()
    }
    pub fn map_fix_draft(&self) -> Option<&FixDraft> {
        self.checks.draft.as_ref()
    }

    pub fn map_checks_follow_instances(&self) -> bool {
        self.checks.report.as_ref().is_some_and(|report| {
            report.instance_dependencies.is_some() || report.shown_instances.is_some()
        })
    }

    pub fn map_checks_stale(&self) -> bool {
        self.checks.report.as_ref().is_some_and(|report| {
            report.generation != self.document_generation
                || report.revision != self.document.revision()
                || report.definitions_revision != self.definitions_serial
                || report.material_generation != self.materials.generation()
                || report.model_generation != self.models.borrow().reload_generation()
                || report.sound_generation != self.sounds.asset_generation()
                || report.particle_generation != self.particles.assets
                || report.map_version.as_deref()
                    != self.document.vmf().world.properties.get("mapversion")
                || report
                    .instance_dependencies
                    .as_ref()
                    .is_some_and(|guard| guard.verify_metadata().is_err())
                || report
                    .instance_texture_shadows
                    .is_some_and(|enabled| enabled != self.compile_options().brush_texture_shadows)
                || report
                    .shown_instances
                    .is_some_and(|serial| serial != self.instances_serial_now())
                || report.source_path != self.path
        })
    }

    fn problem_in_game(
        &self,
        targets: &OutputTargets<'_>,
        reference: &Reference,
        holds_bomb: bool,
    ) -> Option<(&'static str, String)> {
        let target = &reference.target;
        let reached = match targets.findable().by_link(reference) {
            Ok(reached) => reached,
            Err(error) => return Some(("reference_unchecked", error)),
        };
        if reached.is_by_class() && !targets.missing().is_certain() {
            return Some(nothing_named(targets, target));
        }
        match targets.findable().count(&reached) {
            0 => Some(nothing_named(targets, target)),
            count if count > 1 && holds_bomb => Some((
                "ambiguous_bomb_mount",
                format!(
                    "{count} visible entities match {target:?}. CS:S mounts C4 on the first match. Use a unique target name."
                ),
            )),
            _ => None,
        }
    }

    /// The build needs exactly one entity that it can use.
    fn problem_in_build(
        &self,
        targets: &OutputTargets<'_>,
        reference: &Reference,
    ) -> Option<(&'static str, String)> {
        let target = &reference.target;
        let missing = targets.missing();
        Some(match targets.findable().problem_in_build(reference)? {
            BuildProblem::Missing if missing.is_certain() && missing.is_used(target) => (
                "missing_reference",
                format!(
                    "The build cannot use {target} here. Choose an entity of a class that fits."
                ),
            ),
            BuildProblem::Missing => nothing_named(targets, target),
            BuildProblem::WithoutPosition => (
                "missing_reference",
                format!("{target} has no valid origin, so the build cannot use it here."),
            ),
            BuildProblem::Several => (
                "ambiguous_reference",
                format!(
                    "Several entities named {target} fit here, but the build needs exactly one. Rename the others."
                ),
            ),
        })
    }

    pub fn run_map_checks(&mut self, actor: Actor) -> u64 {
        let start = Instant::now();
        let vmf = self.document.vmf();
        let mut result = checks::check(vmf);
        let mut counts = BTreeMap::<u32, usize>::new();
        for id in std::iter::once(vmf.world.id)
            .chain(vmf.world.groups.iter().map(|group| group.id))
            .chain(vmf.solids().map(|solid| solid.id))
            .chain(vmf.entities.iter().map(|entity| entity.id))
        {
            *counts.entry(id).or_default() += 1;
        }
        let mut face_counts = BTreeMap::<u32, usize>::new();
        for side in vmf.solids().flat_map(|solid| &solid.sides) {
            *face_counts.entry(side.id).or_default() += 1;
        }
        let scene = instances::Scene::new(self, &counts, &mut result);
        compiler::map::round_parent_warnings(scene.vmf(), |entity, message| {
            let mut location = scene
                .child_entity(entity)
                .unwrap_or_else(|| checks::Location {
                    object: Some(ObjectId::Entity(entity.id)),
                    path: format!("entity:{}", entity.id),
                    position: entity.origin(),
                    ..Default::default()
                });
            location.property = Some("parentname".into());
            result.add(
                checks::Severity::Warning,
                "round_parent",
                &location,
                message,
                None,
            );
        });
        let shows_instances = !scene.complete() && !scene.is_too_large;
        let shown_instances = shows_instances.then(|| {
            self.map_now();
            self.instances_serial_now()
        });
        let built_map = match &scene.expanded {
            Some(prepared) => LinkCheck::map_from(&self.document, prepared),
            None if shows_instances => self.shown_map(),
            None if scene.is_too_large => {
                CompiledMap::new(&self.document, None).with_unknown_entities()
            }
            None => CompiledMap::new(&self.document, None),
        };
        let output_targets = OutputTargets::in_map(&built_map, &self.document);
        let mut asset_checks = self.game_error.is_none();
        let (materials, models) = if asset_checks {
            match self.game.list("materials", ".vmt").and_then(|materials| {
                self.game
                    .list("models", ".mdl")
                    .map(|models| (materials, models))
            }) {
                Ok((materials, models)) => (
                    materials.into_iter().collect::<BTreeSet<_>>(),
                    models.into_iter().collect::<BTreeSet<_>>(),
                ),
                Err(error) => {
                    asset_checks = false;
                    result.add(
                        Severity::Error,
                        "asset_scan_failed",
                        &Location::default(),
                        format!("Game content could not be inspected: {error}"),
                        None,
                    );
                    (BTreeSet::new(), BTreeSet::new())
                }
            }
        } else {
            (BTreeSet::new(), BTreeSet::new())
        };
        if !asset_checks {
            result.add(
                Severity::Warning,
                "assets_unchecked",
                &Location::default(),
                "Game content could not be fully inspected. Material and model existence checks were skipped.",
                None,
            );
        }
        let has_definitions = self.definitions.classes().next().is_some();
        if !has_definitions {
            result.add(
                Severity::Warning,
                "definitions_unchecked",
                &Location::default(),
                "No FGD is loaded. Entity class and property checks were skipped.",
                None,
            );
        }
        if let Some(class) = self.definitions.class("worldspawn") {
            for (key, value) in vmf.world.properties.iter() {
                if let Some(property) = class.property(key)
                    && let Err(error) = property.validate(value)
                {
                    result.add(
                        Severity::Warning,
                        "property_value",
                        &Location {
                            path: "world".into(),
                            property: Some(key.into()),
                            ..Default::default()
                        },
                        error,
                        None,
                    );
                }
            }
        }
        let mut assets =
            asset_checks.then(|| assets::Checks::new(self, &scene, materials, models, &mut result));
        let mut objectives = objectives::Objectives::default();
        let entity_location = |index: usize| {
            let entity = &vmf.entities[index];
            Location {
                object: Some(ObjectId::Entity(entity.id)),
                position: entity.origin().filter(|point| point.is_finite()),
                hidden: entity.hidden,
                ambiguous: entity.id == 0 || counts[&entity.id] != 1,
                path: format!("entity[{index}]"),
                ..Default::default()
            }
        };
        for (index, entity) in vmf.entities.iter().enumerate() {
            let location = entity_location(index);
            let classname = entity.classname().unwrap_or_default();
            let missing_trigger = objectives.inspect(entity, &location, &mut result);
            if let Some(class) = self.definitions.class(classname) {
                if (class.kind == ClassKind::Solid && entity.solids.is_empty() && !missing_trigger)
                    || (class.kind == ClassKind::Point && !entity.solids.is_empty())
                {
                    result.add(
                        Severity::Warning,
                        "entity_geometry",
                        &location,
                        format!(
                            "{classname} is a {} entity in the FGD, but contains {} brushes.",
                            class.kind.label(),
                            entity.solids.len()
                        ),
                        None,
                    );
                }
                for (key, value) in entity.properties.iter() {
                    if key.eq_ignore_ascii_case("origin") {
                        continue;
                    }
                    if let Some(property) = class.property(key)
                        && !Self::template_field(classname, key, value, &property.kind)
                        && let Err(error) = property.validate(value)
                    {
                        let mut property_location = location.clone();
                        property_location.property = Some(key.into());
                        result.add(
                            Severity::Warning,
                            "property_value",
                            &property_location,
                            error,
                            None,
                        );
                    }
                }
            } else if has_definitions && !classname.is_empty() {
                result.add(Severity::Warning, "unknown_class", &location, format!("{classname} is not declared in the loaded FGD. Custom classes are preserved; verify support in the game."), None);
            }
            if let Some((key, message)) = compiler::instances::unresolved_parameter(entity) {
                result.add(
                    if entity.hidden {
                        Severity::Info
                    } else {
                        Severity::Error
                    },
                    "compiler_entity",
                    &Location {
                        property: Some(key.into()),
                        ..location.clone()
                    },
                    message,
                    None,
                );
            } else if let Some(assets) = &mut assets {
                assets.entity(entity, &location, &[], &mut result);
            }
            for (connection_index, connection) in entity.connections.iter().flatten().enumerate() {
                let mut connection_location = location.clone();
                connection_location.connection = Some(connection_index);
                match map_core::connections::parse(connection).and_then(|spec| {
                    spec.validate(map_core::connections::separator(connection))?;
                    Ok(spec)
                }) {
                    Ok(spec) => {
                        let problems = self.connection_problems(&output_targets, entity.id, &spec);
                        for (code, message) in problems {
                            result.add(
                                Severity::Warning,
                                code,
                                &connection_location,
                                message,
                                None,
                            );
                        }
                    }
                    Err(error) => result.add(
                        Severity::Error,
                        "invalid_connection",
                        &connection_location,
                        error,
                        None,
                    ),
                }
            }
        }
        objectives.finish(&mut result);
        let places = vmf.entities.iter().enumerate().rev();
        let places = places
            .map(|(place, entity)| (entity.id, place))
            .collect::<HashMap<_, _>>();
        let mut problems = HashMap::new();
        for reference in built_map.scan(&self.definitions) {
            if !reference.declared || reference.is_resolved_in_game() {
                continue;
            }
            let references::Location::Property { key, .. } = &reference.location else {
                continue;
            };
            let Some(&index) = places.get(&reference.source) else {
                continue;
            };
            let holds_bomb = references::is_bomb_mount(vmf.entities[index].classname(), key);
            let question = (
                reference.lookup,
                reference.finds_classes,
                holds_bomb,
                reference.target.clone(),
            );
            let problem = problems.entry(question).or_insert_with(|| {
                if reference.lookup == references::Lookup::Game {
                    self.problem_in_game(&output_targets, &reference, holds_bomb)
                } else {
                    self.problem_in_build(&output_targets, &reference)
                }
            });
            let Some((code, message)) = problem.clone() else {
                continue;
            };
            let mut location = entity_location(index);
            location.property = Some(key.clone());
            result.add(Severity::Warning, code, &location, message, None);
        }
        for solid in vmf.solids() {
            let owner = self.document.owner_of_solid(solid.id);
            let hidden = solid.hidden || owner.is_some_and(|owner| matches!(owner, ObjectId::Entity(id) if self.document.entity(id).is_some_and(|entity|entity.hidden)));
            let base = Location {
                object: owner,
                hidden,
                ambiguous: solid.id == 0
                    || counts[&solid.id] != 1
                    || owner.is_some_and(|id| {
                        let (ObjectId::Entity(id) | ObjectId::Solid(id)) = id;
                        counts[&id] != 1
                    }),
                path: format!("solid:{}", solid.id),
                ..Default::default()
            };
            if solid.sides.iter().any(|side| side.displacement.is_some()) && !hidden {
                let detail_owner = match owner {
                    Some(ObjectId::Entity(id)) => self.document.entity(id).is_some_and(|entity| {
                        map_core::brush::is_detail(entity)
                            && entity.properties.get_all("classname").count() == 1
                    }),
                    _ => false,
                };
                if matches!(owner, Some(ObjectId::Entity(_))) && !detail_owner {
                    result.add(
                    Severity::Warning,
                    "compiler_displacement",
                    &base,
                    "Terrain on runtime brush entities is not supported by the native compiler. Detach its parent to world geometry or use func_detail before building.",
                    None,
                );
                }
                for side in &solid.sides {
                    let Some(info) = &side.displacement else {
                        continue;
                    };
                    let mut location = base.clone();
                    location.face = Some(FaceId {
                        solid: solid.id,
                        side: side.id,
                    });
                    location.ambiguous |= side.id == 0 || face_counts[&side.id] != 1;
                    if info.flags.unwrap_or(0) & !14 != 0 {
                        result.add(Severity::Warning,"compiler_displacement_flags",&location,"Terrain has unsupported native collision/bump flags. Keep supported physics, player and ray collision settings before building.",None);
                    }
                    if info.triangle_tags.as_ref().is_some_and(|rows| {
                        rows.iter().flatten().any(|tag| {
                            tag & i32::from(map_core::displacement::triangles::REMOVE) != 0
                        })
                    }) {
                        result.add(Severity::Warning,"compiler_displacement_triangles",&location,"Removed terrain triangles are not supported by the native compiler yet.",None);
                    }
                }
            }
            for side in &solid.sides {
                let message = compiler::instances::unresolved_material(solid.id, side);
                if message.is_none() && assets.is_none() {
                    continue;
                }
                let mut location = base.clone();
                location.ambiguous |= side.id == 0 || face_counts[&side.id] != 1;
                location.face = Some(FaceId {
                    solid: solid.id,
                    side: side.id,
                });
                if let Some(message) = message {
                    result.add(
                        if hidden {
                            Severity::Info
                        } else {
                            Severity::Error
                        },
                        "compiler_material",
                        &location,
                        message,
                        None,
                    );
                } else if let Some(assets) = &mut assets {
                    assets.face(side, &location, &mut result);
                }
            }
        }
        let geometry = assets.map(|mut assets| {
            assets.children(&scene, &mut result);
            assets.finish(&mut result)
        });
        for issue in render::scene::terrain_issues(vmf) {
            if result.issues.iter().any(|existing| {
                existing.location.face == Some(issue.face)
                    && matches!(
                        existing.code,
                        "invalid_displacement" | "displacement_smoothing" | "invalid_brush"
                    )
            }) {
                continue;
            }
            let owner = self.document.owner_of_solid(issue.face.solid);
            let location = Location {
                object: owner,
                face: Some(issue.face),
                ambiguous: owner.is_none_or(|owner| {
                    let id = match owner {
                        ObjectId::Solid(id) | ObjectId::Entity(id) => id,
                    };
                    id == 0 || counts[&id] != 1
                }) || issue.face.solid == 0
                    || counts[&issue.face.solid] != 1
                    || issue.face.side == 0
                    || face_counts[&issue.face.side] != 1,
                ..Default::default()
            };
            result.add(
                Severity::Error,
                "terrain_preview",
                &location,
                issue.message,
                None,
            );
        }
        if scene.complete() {
            check_source_counts(scene.vmf(), &mut result);
            spawns::check(&scene, geometry, &mut result);
        }
        let instance_dependencies = scene.dependencies(&mut result);
        let instance_texture_shadows = (scene.required && self.game_error.is_none())
            .then(|| self.compile_options().brush_texture_shadows);
        result.issues.sort_by_key(|issue| issue.severity);
        self.checks.serial += 1;
        let token = self.checks.serial;
        self.checks.draft = None;
        self.checks.report = Some(MapReport {
            token,
            generation: self.document_generation,
            revision: self.document.revision(),
            definitions_revision: self.definitions_serial,
            material_generation: self.materials.generation(),
            model_generation: self.models.borrow().reload_generation(),
            sound_generation: self.sounds.asset_generation(),
            particle_generation: self.particles.assets,
            map_version: self
                .document
                .vmf()
                .world
                .properties
                .get("mapversion")
                .map(str::to_owned),
            instance_dependencies,
            instance_texture_shadows,
            shown_instances,
            source_path: self.path.clone(),
            elapsed_ms: start.elapsed().as_millis(),
            result,
        });
        self.log(
            actor,
            format!(
                "checked map: {}",
                crate::count::count(
                    self.checks.report.as_ref().unwrap().result.issues.len(),
                    "issue",
                    "issues"
                )
            ),
        );
        token
    }

    pub fn map_checks_json(
        &self,
        severity: Option<&str>,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        if severity.is_some_and(|severity| !matches!(severity, "error" | "warning" | "info")) {
            return Err("Severity must be error, warning or info".into());
        }
        let Some(report) = &self.checks.report else {
            return Ok(
                json!({"report":null,"issues":[],"total":0,"stale":false,"fix_preview":null}),
            );
        };
        let query = query.to_ascii_lowercase();
        let matching = report
            .result
            .issues
            .iter()
            .enumerate()
            .filter(|(_, issue)| {
                severity.is_none_or(|severity| severity == issue.severity.label())
                    && format!(
                        "{} {} {} {}",
                        issue.code,
                        issue.message,
                        issue.location.path,
                        issue.location.object.map(object_name).unwrap_or_default()
                    )
                    .to_ascii_lowercase()
                    .contains(&query)
            })
            .collect::<Vec<_>>();
        let issues = matching
            .iter()
            .skip(offset)
            .take(limit.clamp(1, 200))
            .map(|(index, issue)| issue_json(*index, issue))
            .collect::<Vec<_>>();
        Ok(
            json!({"report":report.token.to_string(),"generation":report.generation,"revision":report.revision,"definitions_revision":report.definitions_revision,"elapsed_ms":report.elapsed_ms,
            "stale":self.map_checks_stale(), "total":report.result.issues.len(),"matching":matching.len(),"offset":offset,"issues":issues,"omitted":report.result.omitted,
            "counts":{"error":report.result.issues.iter().filter(|issue|issue.severity==Severity::Error).count(),"warning":report.result.issues.iter().filter(|issue|issue.severity==Severity::Warning).count(),"info":report.result.issues.iter().filter(|issue|issue.severity==Severity::Info).count()},
            "fix_preview":self.map_fix_preview_json(),"notes":["Checks inspect applied map data, including hidden objects; pending edit previews are excluded.",spawns::SCOPE,"These checks do not prove the map is leak-free or playable. Compile and test in CS:S.","Asset and spawn checks include resolved visible instances. Child issues select the root helper. A dependency warning can leave that branch incomplete. Checks do not evaluate runtime scripts or decode all textures and sounds."]}),
        )
    }

    fn check_map_report(&self, token: u64) -> Result<&MapReport, String> {
        let report = self.checks.report.as_ref().ok_or("Run map checks first")?;
        if report.token != token {
            return Err("Map check report was replaced; read the current report".into());
        }
        if self.map_checks_stale() {
            return Err("Check results are stale; run map checks again".into());
        }
        Ok(report)
    }

    pub fn select_map_issue(
        &mut self,
        actor: Actor,
        token: u64,
        index: usize,
        frame: bool,
        aspect: f32,
    ) -> Result<(), String> {
        let issue = self
            .check_map_report(token)?
            .result
            .issues
            .get(index)
            .ok_or("Issue does not exist")?
            .clone();
        if issue.location.ambiguous {
            return Err(
                "This issue has duplicate or invalid IDs; it cannot be selected unambiguously"
                    .into(),
            );
        }
        let object = issue
            .location
            .object
            .ok_or("This is a map-wide issue with no selectable object")?;
        if frame && (!aspect.is_finite() || aspect <= 0.0) {
            return Err("View aspect must be finite and positive".into());
        }
        if let Some(face) = issue.location.face {
            self.select_faces(&[face], SelectMode::Replace)?;
        } else {
            self.set_face_mode(false);
            self.select(&[object], SelectMode::Replace)?;
        }
        if frame {
            self.frame_selection(actor, aspect)?;
        }
        Ok(())
    }

    pub fn preview_map_fixes(&mut self, token: u64, indices: &[usize]) -> Result<(), String> {
        if indices.is_empty() || indices.len() > 200 {
            return Err("Choose between 1 and 200 issues to repair".into());
        }
        let report = self.check_map_report(token)?;
        let indices = indices
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let mut changes = Vec::new();
        for index in &indices {
            let issue = report
                .result
                .issues
                .get(*index)
                .ok_or("Issue does not exist")?;
            let fix = issue
                .fix
                .ok_or("This issue has no automatic repair; inspect and edit it manually")?;
            let (Fix::ResetProjection(face) | Fix::ResetLightmapScale(face)) = fix;
            let side =
                map_core::surface::side(&self.document, face).ok_or("Face no longer exists")?;
            let (before, after) = match fix {
                Fix::ResetProjection(_) => {
                    let normal = Plane::from_points(side.plane.0)
                        .ok_or("Face plane is invalid")?
                        .normal;
                    let (u, v) = map_core::edit::world_texture_axes(normal);
                    (
                        json!({"u":side.u_axis.axis.to_array(),"v":side.v_axis.axis.to_array(),"scale":[side.u_axis.scale,side.v_axis.scale],"shift":[side.u_axis.offset,side.v_axis.offset],"rotation":side.rotation}),
                        json!({"u":u.to_array(),"v":v.to_array(),"scale":([map_core::edit::DEFAULT_TEXTURE_SCALE;2]),"shift":[0,0],"rotation":0}),
                    )
                }
                Fix::ResetLightmapScale(_) => (
                    json!({"lightmap_scale":side.lightmap_scale}),
                    json!({"lightmap_scale":map_core::edit::DEFAULT_LIGHTMAP_SCALE}),
                ),
            };
            changes.push(json!({"issue":index.to_string(),"face":{"solid":face.solid,"side":face.side},"description":issue.message,"before":before,"after":after}));
        }
        self.checks.serial += 1;
        self.checks.draft = Some(FixDraft {
            token: self.checks.serial,
            report: token,
            issues: indices,
            changes,
        });
        Ok(())
    }

    pub fn map_fix_preview_json(&self) -> Value {
        self.checks.draft.as_ref().map_or(Value::Null,|draft|json!({"token":draft.token.to_string(),"report":draft.report.to_string(),"stale":self.map_checks_stale(),"changes":draft.changes}))
    }

    pub fn cancel_map_fixes(&mut self, token: u64) -> Result<(), String> {
        if self
            .checks
            .draft
            .as_ref()
            .is_none_or(|draft| draft.token != token)
        {
            return Err("Repair preview was closed or replaced".into());
        }
        self.checks.draft = None;
        self.checks.serial += 1;
        Ok(())
    }

    pub fn apply_map_fixes(&mut self, actor: Actor, token: u64) -> Result<usize, String> {
        self.require_seen_draft(actor, "map_fix")?;
        let draft = self
            .checks
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Repair preview was closed or replaced")?
            .clone();
        let report = self.check_map_report(draft.report)?;
        let fixes = draft
            .issues
            .iter()
            .map(|index| report.result.issues[*index].fix.unwrap())
            .collect::<Vec<_>>();
        self.edit(actor, "repair map issues", |tx| {
            for fix in &fixes {
                let (Fix::ResetProjection(face) | Fix::ResetLightmapScale(face)) = *fix;
                let owner = tx
                    .document()
                    .owner_of_solid(face.solid)
                    .ok_or_else(|| map_core::EditError::Invalid("Brush no longer exists".into()))?;
                let solid = match owner {
                    ObjectId::Solid(id) => tx.solid_mut(id)?,
                    ObjectId::Entity(id) => tx
                        .entity_mut(id)?
                        .solids
                        .iter_mut()
                        .find(|solid| solid.id == face.solid)
                        .ok_or_else(|| {
                            map_core::EditError::Invalid("Brush no longer exists".into())
                        })?,
                };
                let side = solid
                    .sides
                    .iter_mut()
                    .find(|side| side.id == face.side)
                    .ok_or_else(|| map_core::EditError::Invalid("Face no longer exists".into()))?;
                match fix {
                    Fix::ResetProjection(_) => {
                        let normal = Plane::from_points(side.plane.0)
                            .ok_or_else(|| {
                                map_core::EditError::Invalid("Invalid face plane".into())
                            })?
                            .normal;
                        let (u, v) = map_core::edit::world_texture_axes(normal);
                        side.u_axis = UvAxis {
                            axis: u,
                            offset: 0.0,
                            scale: map_core::edit::DEFAULT_TEXTURE_SCALE,
                        };
                        side.v_axis = UvAxis {
                            axis: v,
                            offset: 0.0,
                            scale: map_core::edit::DEFAULT_TEXTURE_SCALE,
                        };
                        side.rotation = 0.0;
                    }
                    Fix::ResetLightmapScale(_) => {
                        side.lightmap_scale = map_core::edit::DEFAULT_LIGHTMAP_SCALE
                    }
                }
            }
            Ok(())
        })?;
        self.checks.draft = None;
        self.run_map_checks(actor);
        Ok(fixes.len())
    }
}

impl State {
    pub(super) fn reset_document(&mut self) {
        self.report = None;
        self.draft = None;
        self.serial += 1;
    }

    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.draft
            .as_ref()
            .map(|draft| serde_json::json!([self.serial, draft.token, draft.report, draft.issues]))
    }
}
