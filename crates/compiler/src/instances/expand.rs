use std::collections::VecDeque;
use std::sync::Arc;

use map_core::{EditError, Transaction, edit};
use source_formats::keyvalues;

use super::*;

struct Child {
    vmf: Arc<Vmf>,
    identity: FileIdentity,
    bytes: usize,
    binding_parameters: bool,
    region: bool,
    ordering: Arc<ordering::ScopePlan>,
}

/// How much looking at a root instance and its files took.
pub(super) struct Survey {
    scenes: VecDeque<Arc<Vmf>>,
    region_excluded: usize,
    work: usize,
}

/// What the instance that is being placed adds to the map.
#[derive(Default)]
struct Placed {
    provenance: Provenance,
    scoped_outputs: BTreeMap<u32, Vec<usize>>,
    static_prop_poses: StaticPropPoses,
    static_prop_bindings: StaticPropBindings,
    origin_custody: Vec<map_core::instance_order::OriginCustody>,
    /// Why the build refuses a name in it.
    misnamed: Option<Diagnostic>,
    /// Why it cannot be placed, and where in it.
    problem: Option<NameError>,
}

struct EntitySpec<'a> {
    graph: &'a runtime::Graph<'a>,
    kind: entities::Kind,
    binding: Option<crate::lighting_origins::Binding>,
}

pub(super) struct ExpandedSources {
    pub stats: InstanceStats,
    pub provenance: Provenance,
    pub occurrence_budget: occurrences::OccurrenceBudget,
    pub static_prop_poses: StaticPropPoses,
    pub static_prop_bindings: StaticPropBindings,
    pub files: Vec<(String, FileIdentity)>,
    /// Files with contents that cannot be used.
    pub refused_files: Vec<(String, FileIdentity)>,
    pub missing_files: Vec<(String, String)>,
    pub unusable_files: Vec<(String, FileStamp)>,
    pub has_unread_files: bool,
    pub material_sources: Option<crate::asset_sources::BuildMaterialSources>,
    pub ordering: BTreeMap<String, Arc<ordering::ScopePlan>>,
    pub work: usize,
    pub origin_custody: Vec<map_core::instance_order::OriginCustody>,
    pub nested_counts: BTreeMap<u32, map_core::instance_order::NestedCounts>,
}

/// First every root instance is surveyed, which reads all files. Then they are
/// placed one after the other, so a refused one leaves nothing behind.
pub(super) struct Expansion<'a> {
    source: &'a SourceContext,
    control: &'a Control,
    report: &'a mut Report,
    /// Every file that was read, or why it cannot be used anywhere.
    files: BTreeMap<String, Result<Arc<Child>, String>>,
    refused_files: BTreeMap<String, FileIdentity>,
    /// The paths that lead to no file, and why.
    missing_files: BTreeMap<String, String>,
    /// Folders, files that are too large, and the map itself.
    unusable_files: BTreeMap<String, FileStamp>,
    has_unread_files: bool,
    bytes: usize,
    nodes: usize,
    /// For all files, whether or not they can be used.
    file_work: usize,
    survey_work: usize,
    /// For files and all instances that are placed.
    work: usize,
    /// What was placed for instances that are left out.
    wasted_work: usize,
    wasted_terrain_work: usize,
    objects: usize,
    sides: usize,
    terrain: terrain::Budget,
    stats: InstanceStats,
    provenance: Provenance,
    scoped_outputs: BTreeMap<u32, Vec<usize>>,
    occurrence_budget: occurrences::OccurrenceBudget,
    current_occurrence: Option<Arc<OccurrencePath>>,
    static_prop_poses: StaticPropPoses,
    static_prop_bindings: StaticPropBindings,
    names: names::Plan,
    placed: Placed,
    purpose: PreparationPurpose<'a>,
    materials: Option<crate::materials::Materials<'a>>,
    material_sources: Option<crate::asset_sources::BuildMaterialSources>,
    terrain_materials: Option<crate::map::terrain::MaterialPolicy>,
    checked_cutouts: std::collections::BTreeSet<usize>,
    origin_custody: Vec<map_core::instance_order::OriginCustody>,
}

/// How much of the limits for all instances together is used.
struct Used {
    work: usize,
    objects: usize,
    sides: usize,
    terrain: terrain::Budget,
    stats: InstanceStats,
    occurrence_budget: occurrences::OccurrenceBudget,
}

impl<'a> Expansion<'a> {
    pub fn new(
        vmf: &Vmf,
        source: &'a SourceContext,
        control: &'a Control,
        report: &'a mut Report,
        purpose: PreparationPurpose<'a>,
        work: usize,
    ) -> Result<Self, String> {
        Ok(Self {
            source,
            control,
            report,
            files: BTreeMap::new(),
            refused_files: BTreeMap::new(),
            missing_files: BTreeMap::new(),
            unusable_files: BTreeMap::new(),
            has_unread_files: false,
            bytes: 0,
            nodes: 0,
            file_work: work,
            survey_work: 0,
            work: 0,
            wasted_work: 0,
            wasted_terrain_work: 0,
            objects: vmf.object_ids().count(),
            sides: vmf.side_ids().count(),
            terrain: terrain::Budget::default(),
            stats: InstanceStats::default(),
            provenance: BTreeMap::new(),
            scoped_outputs: BTreeMap::new(),
            occurrence_budget: occurrences::OccurrenceBudget::default(),
            current_occurrence: None,
            static_prop_poses: BTreeMap::new(),
            static_prop_bindings: BTreeMap::new(),
            names: names::Plan::new(vmf, control)?,
            placed: Placed::default(),
            purpose,
            materials: None,
            material_sources: None,
            terrain_materials: None,
            checked_cutouts: std::collections::BTreeSet::new(),
            origin_custody: Vec::new(),
        })
    }

    fn record_origin(&mut self, key: String, legacy: LegacyOrigin) -> Result<(), EditError> {
        let occurrence = self.current_occurrence.as_ref().ok_or_else(|| {
            EditError::Invalid("Expanded source has no captured helper occurrence".into())
        })?;
        self.occurrence_budget
            .slot(self.control)
            .map_err(EditError::Invalid)?;
        let source = SourceOrigin {
            legacy,
            occurrence: Arc::clone(occurrence),
        };
        if self.provenance.contains_key(&key)
            || self.placed.provenance.insert(key, source).is_some()
        {
            return Err(EditError::Invalid(
                "Expanded source provenance is duplicated".into(),
            ));
        }
        Ok(())
    }

    fn child(
        &mut self,
        relative: &str,
        owner: &Entity,
        ancestors: &[FileIdentity],
    ) -> Result<Arc<Child>, NameError> {
        let known = match self.files.get(relative) {
            Some(known) => known.clone(),
            None if self.files.len() >= MAX_FILES => {
                Err(format!("Instances exceed {MAX_FILES} unique files"))
            }
            None => {
                let terrain = self.terrain.clone();
                let child = self.read_file(relative).and_then(|(identity, input)| {
                    let child = self.load(relative, owner, identity.clone(), &input);
                    if child.is_err() {
                        self.refused_files.insert(relative.to_owned(), identity);
                    }
                    child.map(Arc::new)
                });
                if child.is_err() {
                    self.terrain.drop_source(&terrain);
                }
                self.files.insert(relative.to_owned(), child.clone());
                child
            }
        };
        let usable = known.and_then(|child| {
            check_cycle(&child.identity, ancestors)?;
            Ok(child)
        });
        usable.map_err(|reason| NameError::from(reason).within(instance(relative)))
    }

    fn read_file(&mut self, relative: &str) -> Result<(FileIdentity, Cow<'a, [u8]>), String> {
        let path = resolve_path(self.source, relative).map_err(|error| {
            let reason = error.to_string();
            self.missing_files
                .insert(relative.to_owned(), reason.clone());
            reason
        })?;
        let limit = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES.saturating_sub(self.bytes));
        let before = FileStamp::capture_container(&path);
        let file = self.read_existing(relative, &path, limit);
        let is_unusable = match &file {
            Ok((identity, _)) => identity.same_file(&self.source.root),
            Err(_) => before
                .as_ref()
                .is_ok_and(|before| !before.is_file_within(limit as u64)),
        };
        if let (true, Ok(before)) = (is_unusable, before) {
            self.unusable_files.insert(relative.to_owned(), before);
        } else {
            self.has_unread_files |= file.is_err() || is_unusable;
        }
        let (identity, input) = file?;
        check_cycle(&identity, std::slice::from_ref(&self.source.root))?;
        Ok((identity, input))
    }

    fn read_existing(
        &self,
        relative: &str,
        path: &Path,
        limit: usize,
    ) -> Result<(FileIdentity, Cow<'a, [u8]>), String> {
        Ok(match self.purpose.changed_file() {
            Some((file, text)) if file == relative => {
                if text.len() > limit {
                    return Err(format!(
                        "The edited text exceeds the remaining {limit} source bytes"
                    ));
                }
                let identity =
                    FileIdentity::capture_bounded(path, MAX_FILE_BYTES as u64, self.control)
                        .map_err(|error| error.to_string())?;
                (identity, Cow::Borrowed(text.as_bytes()))
            }
            _ => {
                let (identity, input) =
                    FileIdentity::read_bounded(path, limit as u64, self.control)
                        .map_err(|error| error.to_string())?;
                (identity, Cow::Owned(input))
            }
        })
    }

    fn load(
        &mut self,
        relative: &str,
        owner: &Entity,
        identity: FileIdentity,
        input: &[u8],
    ) -> Result<Child, String> {
        self.bytes = self.bytes.saturating_add(input.len());
        if self.bytes > MAX_TOTAL_BYTES {
            return Err(format!("Instance sources exceed {MAX_TOTAL_BYTES} bytes"));
        }
        let text = std::str::from_utf8(input).map_err(|error| error.to_string())?;
        let parsed = keyvalues::parse_bounded(
            text,
            MAX_DEPTH,
            MAX_FILE_NODES.min(MAX_TOTAL_NODES.saturating_sub(self.nodes)),
        )
        .map_err(|error| error.to_string())?;
        let mut stack = parsed
            .iter()
            .map(|node| {
                (
                    node,
                    false,
                    node.key == map_core::texture_atlas::regions::KEY,
                )
            })
            .collect::<Vec<_>>();
        while let Some((node, hidden, editor_only)) = stack.pop() {
            self.control.checkpoint()?;
            self.nodes += 1;
            if let Some(children) = node.children() {
                if !editor_only && node.key.eq_ignore_ascii_case("dispinfo") {
                    let result = if hidden {
                        terrain::hidden_source_grid(children, &mut self.terrain, self.control)
                    } else {
                        terrain::source_grid(children, &mut self.terrain, self.control)
                    };
                    result?;
                }
                let hidden = hidden || node.key == "hidden";
                stack.extend(children.iter().map(|child| (child, hidden, editor_only)));
            }
        }
        if self.nodes > MAX_TOTAL_NODES {
            return Err(format!("Instance sources exceed {MAX_TOTAL_NODES} nodes"));
        }
        let mut child = Cow::Owned(Vmf::from_nodes(&parsed).map_err(|error| error.to_string())?);
        outputs::normalize(
            &mut child,
            Some(self.source.definitions()),
            &mut self.file_work,
            self.control,
        )?;
        let mut child = child.into_owned();
        validate_precise(&child, self.control)?;
        if crate::lighting::emission::material_emission_native_direct(&child.world.properties)? {
            return Err("Child Native direct emission is unsupported; enable the policy in the root World settings".into());
        }
        if crate::lighting::emission::material_emission_exact_visibility(&child.world.properties)? {
            return Err("Child Exact emission visibility is unsupported; enable the policy in the root World settings".into());
        }
        if crate::lighting::emission::file(&child.world.properties)?.is_some() {
            return Err("Child Emission file is unsupported; select the assembled material declaration file in the root World settings".into());
        }
        let ordering = Arc::new(ordering::ScopePlan::capture(
            &child,
            false,
            &mut self.file_work,
            self.control,
        )?);
        child_metadata(&child)?;
        let region = map_core::compile_region::active(&child)
            .map_err(|error| error.to_string())?
            .is_some();
        let declaration = parameter_declaration(&child).map_err(|error| error.message)?;
        if self.purpose.is_collapse()
            && let Some(id) = declaration
        {
            collapse::helper(
                child
                    .entities
                    .iter()
                    .find(|entity| entity.id == id)
                    .unwrap(),
            )?;
        }
        if let Some(id) = declaration {
            child.entities.retain(|entity| entity.id != id);
        }
        let ignored = child
            .world
            .properties
            .iter()
            .filter(|(key, _)| {
                !key.eq_ignore_ascii_case("classname")
                    && !key.eq_ignore_ascii_case("mapversion")
                    && !map_core::editor_metadata::is_storage_key(key)
            })
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        if !ignored.is_empty() {
            let keys = ignored
                .iter()
                .take(16)
                .map(|key| map_core::entity_helpers::bounded_preview(key, 64))
                .collect::<Vec<_>>()
                .join(", ");
            self.report.diagnostics.push(Diagnostic::warning(
                format!(
                    "Instance {relative}: {} child world settings are ignored ({keys}; showing at most 16 keys); root world settings remain authoritative",
                    ignored.len(),
                ),
                Some(format!("entity:{}", owner.id)),
                owner.origin(),
            ));
        }
        Ok(Child {
            region,
            binding_parameters: bindings::needs_bindings(&child),
            ordering,
            vmf: Arc::new(child),
            identity,
            bytes: input.len(),
        })
    }

    /// Reads the files of a root instance and notes its names, before anything is placed.
    pub fn survey(&mut self, root: &Entity) -> Result<Survey, NameError> {
        self.check_wasted_work()?;
        let allowance = MAX_SURVEY_WORK.saturating_sub(self.survey_work);
        if allowance == 0 {
            return Err("Not looked into, because the instances need too much work".into());
        }
        admit_helper(root, false)?;
        let unavailable = MAX_GEOMETRY_WORK.saturating_sub(allowance);
        let mut survey = Survey {
            work: unavailable,
            scenes: VecDeque::new(),
            region_excluded: 0,
        };
        let mut path = Vec::with_capacity(MAX_EXPANSION_DEPTH);
        let mut ancestors = vec![self.source.root.clone()];
        let surveyed =
            self.survey_placement(root, root, &mut path, &mut ancestors, &mut 0, &mut survey);
        survey.work -= unavailable;
        self.survey_work += survey.work;
        if let Err(error) = surveyed {
            self.names.forget(root.id);
            return Err(error);
        }
        Ok(survey)
    }

    fn survey_placement(
        &mut self,
        helper: &Entity,
        owner: &Entity,
        path: &mut Vec<u32>,
        ancestors: &mut Vec<FileIdentity>,
        placements: &mut usize,
        survey: &mut Survey,
    ) -> Result<(), NameError> {
        self.control.checkpoint()?;
        if path.len() >= MAX_EXPANSION_DEPTH {
            return Err(
                format!("Instance expansion exceeds {MAX_EXPANSION_DEPTH} helper levels").into(),
            );
        }
        *placements += 1;
        if *placements > MAX_INSTANCES {
            return Err(too_many_placements().into());
        }
        let relative = filename(helper.properties.get("file").unwrap())?;
        let child = self.child(&relative, owner, ancestors)?;
        let within = |error: NameError| error.within(instance(&relative));
        let bindings = bindings::Bindings::new(helper)?;
        let (size, template) = (child.bytes, child.binding_parameters);
        let mut scene = Arc::clone(&child.vmf);
        let mut order = Arc::clone(&child.ordering);
        if template || !bindings.is_empty() || child.region {
            names::charge(&mut survey.work, size, self.control)?;
            let effective = Arc::make_mut(&mut scene);
            if template || !bindings.is_empty() {
                bindings
                    .apply_child(
                        effective,
                        size,
                        self.source.definitions(),
                        &mut survey.work,
                        self.control,
                    )
                    .map_err(within)?;
            }
            if child.region {
                if let Some((game, _)) = self.purpose.materials() {
                    self.prepare_materials(game);
                }
                if let Some((message, omitted)) = regions::filter(
                    effective,
                    Arc::make_mut(&mut order),
                    self.materials.as_mut(),
                    self.purpose,
                    &mut survey.work,
                    self.control,
                )
                .map_err(NameError::from)
                .map_err(within)?
                {
                    survey.region_excluded += omitted;
                    self.report.diagnostics.push(Diagnostic::warning(
                        format!("Instance {relative}: {message}"),
                        Some(format!("entity:{}", owner.id)),
                        owner.origin(),
                    ));
                }
            }
            if template || !bindings.is_empty() {
                self.bound_surfaces(&child.vmf, effective)
                    .map_err(NameError::from)
                    .map_err(within)?;
            }
        }
        if self.purpose.is_collapse() {
            collapse::child(&scene)
                .map_err(NameError::from)
                .map_err(within)?;
            if self.purpose.materials().is_none()
                && scene
                    .entities
                    .iter()
                    .any(|e| !e.hidden && brush_models::is_model(e))
            {
                return Err(within(
                    "Editable brush-model collapse requires material-aware preparation".into(),
                ));
            }
        }
        path.push(helper.id);
        ancestors.push(child.identity.clone());
        self.names
            .capture(helper, path.clone(), order, &mut survey.work, self.control)?;
        survey.scenes.push_back(Arc::clone(&scene));
        for nested in scene
            .entities
            .iter()
            .filter(|e| !e.hidden && is_instance(e))
        {
            admit_helper(nested, false)
                .map_err(|error| within(error.within(format!("Child instance {}", nested.id))))?;
            self.survey_placement(nested, owner, path, ancestors, placements, survey)
                .map_err(within)?;
        }
        ancestors.pop();
        path.pop();
        Ok(())
    }

    /// All files are known now, so no later problem is about a file.
    pub fn begin_placing(&mut self, order: &ordering::ScopePlan) -> Result<(), String> {
        self.work = self.file_work;
        self.names.number(order, self.control)
    }

    /// Places a root instance with everything in it, or nothing of it.
    pub fn place(
        &mut self,
        document: &mut Document,
        root: &Entity,
        mut survey: Survey,
    ) -> Result<(), Diagnostic> {
        let refused = |error: String| refusal(root, error.into());
        self.check_wasted_work().map_err(refused)?;
        if self.work.saturating_add(survey.work) > MAX_GEOMETRY_WORK {
            return Err(refused(
                "Instances exceed the shared geometry-work limit".into(),
            ));
        }
        self.work += survey.work;
        let before = self.used();
        let placed = document.edit("expand brush instance", |tx| {
            let mut transforms = Vec::with_capacity(MAX_EXPANSION_DEPTH);
            self.helper(tx, root, root, &mut transforms, &mut survey.scenes)
        });
        if let Err(error) = placed {
            let Placed {
                misnamed, problem, ..
            } = self.take_back(before);
            self.work -= survey.work;
            let problem = problem.unwrap_or_else(|| error.to_string().into());
            return Err(misnamed.unwrap_or_else(|| refusal(root, problem)));
        }
        self.stats.region_excluded += survey.region_excluded;
        self.keep_placed();
        Ok(())
    }

    fn helper(
        &mut self,
        tx: &mut Transaction<'_>,
        helper: &Entity,
        owner: &Entity,
        transforms: &mut Vec<edit::Transform>,
        scenes: &mut VecDeque<Arc<Vmf>>,
    ) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        let depth = transforms.len() + 1;
        if self.stats.instances >= MAX_INSTANCES {
            return Err(EditError::Invalid(too_many_placements()));
        }
        let relative =
            filename(helper.properties.get("file").unwrap()).map_err(EditError::Invalid)?;
        let scene = scenes
            .pop_front()
            .ok_or_else(|| EditError::Invalid(format!("Instance {relative} was not surveyed")))?;
        let angles = vector(helper, "angles").map_err(EditError::Invalid)?;
        transforms.push(edit::Transform {
            translation: vector(helper, "origin").map_err(EditError::Invalid)?,
            rotation: DVec3::new(angles.z, angles.x, angles.y),
            texture_lock: true,
            texture_scale_lock: Some(true),
            ..Default::default()
        });
        self.stats.instances += 1;
        self.stats.max_expansion_depth = self.stats.max_expansion_depth.max(depth);
        let previous_occurrence = self.current_occurrence.clone();
        self.current_occurrence = Some(
            self.occurrence_budget
                .enter(
                    previous_occurrence.clone(),
                    helper.id,
                    &relative,
                    self.control,
                )
                .map_err(EditError::Invalid)?,
        );
        let result: Result<(), EditError> = (|| {
            let target_positions = targets::positions(&scene, &mut self.work, self.control)
                .map_err(EditError::Invalid)?;
            child_admission(
                &scene,
                self.control,
                &target_positions,
                self.source.definitions(),
            )
            .map_err(EditError::Invalid)?;
            brush_models::check_window_poses(&scene, &mut self.work, self.control)
                .map_err(EditError::Invalid)?;
            let local_names = names::LocalIndex::new(&scene, &mut self.work, self.control)
                .map_err(EditError::Invalid)?;
            let graph = runtime::Graph::new(
                &scene,
                self.source.definitions(),
                &mut self.work,
                self.control,
            )
            .map_err(EditError::Invalid)?;
            let mut local_helpers = BTreeMap::new();
            let mut local_sides = scene
                .entities
                .iter()
                .any(|entity| {
                    !entity.hidden
                        && (cubemaps::has_manual_bindings(entity) || overlays::is_helper(entity))
                })
                .then(BTreeMap::new);
            let mut displacement_sides = scene
                .entities
                .iter()
                .any(|entity| !entity.hidden && overlays::is_helper(entity))
                .then(BTreeMap::new);
            let mut manual_cubemaps = Vec::new();
            let mut overlay_bindings = Vec::new();
            for entity in scene.entities.iter().filter(|entity| {
                !entity.hidden
                    && matches!(entity.classname(), Some("info_lighting" | "info_target"))
            }) {
                let kind = entities::kind(entity).unwrap();
                let generated = self
                    .entity(
                        tx,
                        entity,
                        EntitySpec {
                            graph: &graph,
                            kind,
                            binding: None,
                        },
                        owner.id,
                        &relative,
                        transforms,
                    )
                    .map_err(|error| {
                        EditError::Invalid(format!("Child {} {}: {error}", kind.label(), entity.id))
                    })?;
                if self.purpose.is_collapse() {
                    tx.entity_mut(generated)?.editor = entity.editor.clone();
                }
                names::charge(&mut self.work, 1, self.control).map_err(EditError::Invalid)?;
                local_helpers.insert(entity.id, generated);
            }
            for solid in scene.world.solids.iter().filter(|solid| !solid.hidden) {
                self.solid(
                    tx,
                    solid,
                    None,
                    owner.id,
                    &relative,
                    transforms,
                    local_sides.as_mut(),
                    displacement_sides.as_mut(),
                )?;
            }
            for entity in scene.entities.iter().filter(|entity| !entity.hidden) {
                self.control.checkpoint().map_err(EditError::Invalid)?;
                if entity
                    .classname()
                    .is_some_and(|class| class.eq_ignore_ascii_case("func_instance"))
                {
                    self.helper(tx, entity, owner, transforms, scenes)?;
                } else if brush_models::is_model(entity) {
                    self.brush_model(tx, entity, &graph, owner.id, &relative, transforms)
                        .map_err(|error| {
                            EditError::Invalid(format!("Child brush model {}: {error}", entity.id))
                        })?;
                } else if visclusters::is_helper(entity) {
                    self.viscluster(tx, entity, owner.id, &relative, transforms)
                        .map_err(|error| {
                            EditError::Invalid(format!("Child viscluster {}: {error}", entity.id))
                        })?;
                } else if occluders::is_helper(entity) {
                    self.occluder(tx, entity, &graph, owner.id, &relative, transforms)
                        .map_err(|error| {
                            EditError::Invalid(format!("Child occluder {}: {error}", entity.id))
                        })?;
                } else if overlays::is_helper(entity) {
                    let generated = self
                        .overlay(tx, entity, &graph, owner.id, &relative, transforms)
                        .map_err(|error| {
                            EditError::Invalid(format!("Child overlay {}: {error}", entity.id))
                        })?;
                    overlay_bindings.push((entity.id, generated));
                } else if cubemaps::is_helper(entity) {
                    let generated = self
                        .cubemap(tx, entity, owner.id, &relative, transforms)
                        .map_err(|error| {
                            EditError::Invalid(format!("Child cubemap {}: {error}", entity.id))
                        })?;
                    if self.purpose.is_collapse() {
                        tx.entity_mut(generated)?.editor = entity.editor.clone();
                    }
                    if cubemaps::has_manual_bindings(entity) {
                        manual_cubemaps.push((entity, generated));
                    }
                } else if let Some(kind) = entities::kind(entity) {
                    if matches!(
                        kind,
                        entities::Kind::LightingOrigin | entities::Kind::SpotlightTarget
                    ) {
                        continue;
                    }
                    let result: Result<(), EditError> = (|| {
                        let mut spec = EntitySpec {
                            graph: &graph,
                            kind,
                            binding: None,
                        };
                        if matches!(kind, entities::Kind::StaticProp)
                            && let Some(reference) = entity
                                .properties
                                .get("lightingorigin")
                                .filter(|value| !value.is_empty())
                        {
                            use crate::lighting_origins::Binding;
                            let binding = local_names
                                .helpers
                                .get(reference)
                                .and_then(|id| local_helpers.get(id))
                                .copied()
                                .map_or(Binding::Missing, Binding::Helper);
                            binding.helper().map_err(|error| {
                                EditError::Invalid(format!("{error}: {reference}"))
                            })?;
                            spec.binding = Some(binding);
                        }
                        if matches!(kind, entities::Kind::Spot) {
                            targets::check_poses(
                                entity,
                                &target_positions,
                                transforms,
                                &mut self.work,
                                self.control,
                            )
                            .map_err(EditError::Invalid)?;
                        }
                        let generated =
                            self.entity(tx, entity, spec, owner.id, &relative, transforms)?;
                        if self.purpose.is_collapse() {
                            tx.entity_mut(generated)?.editor = entity.editor.clone();
                        }
                        Ok(())
                    })();
                    result.map_err(|error| {
                        EditError::Invalid(format!("Child {} {}: {error}", kind.label(), entity.id))
                    })?;
                } else {
                    self.detail(
                        tx,
                        entity,
                        owner.id,
                        &relative,
                        transforms,
                        local_sides.as_mut(),
                        displacement_sides.as_mut(),
                    )?;
                }
            }
            for (original, generated) in manual_cubemaps {
                let rewritten = cubemaps::remap_sides(
                    original,
                    local_sides.as_ref().unwrap(),
                    &mut self.work,
                    self.control,
                )
                .map_err(|error| {
                    EditError::Invalid(format!("Child cubemap {}: {error}", original.id))
                })?;
                tx.entity_mut(generated)?.properties.set("sides", rewritten);
            }
            for (original, generated) in overlay_bindings {
                let overlay = tx.entity_mut(generated)?;
                let rewritten = overlays::remap_sides(
                    overlay,
                    local_sides.as_ref().unwrap(),
                    displacement_sides.as_ref().unwrap(),
                    &mut self.work,
                    self.control,
                )
                .map_err(|error| {
                    EditError::Invalid(format!("Child overlay {original}: {error}"))
                })?;
                overlay.properties.set("sides", rewritten);
            }
            Ok(())
        })();
        self.current_occurrence = previous_occurrence;
        transforms.pop();
        result.inspect_err(|error| {
            let problem = self.placed.problem.take();
            let problem = problem.unwrap_or_else(|| error.to_string().into());
            self.placed.problem = Some(problem.within(instance(&relative)));
        })
    }

    fn runtime_helper(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        graph: &runtime::Graph<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<Entity, EditError> {
        let class = original
            .classname()
            .ok_or_else(|| EditError::Invalid("Child helper needs a classname".into()))?;
        let mut entity = Entity::new(tx.new_object_id()?, class);
        entity.properties = original.properties.clone();
        entity.connections = original.connections.clone();
        self.name(
            &mut entity,
            original,
            entities::Kind::Runtime,
            graph,
            owner,
            relative,
            transforms,
        )?;
        if self.purpose.is_collapse() {
            entity.editor = original.editor.clone();
        }
        Ok(entity)
    }

    fn overlay(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        graph: &runtime::Graph<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<u32, EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        self.objects = self.objects.saturating_add(1);
        let property_bytes = runtime::field_bytes(original);
        let work = property_bytes
            .and_then(|bytes| bytes.checked_add(overlays::POSE_WORK))
            .and_then(|work| work.checked_mul(transforms.len() + 2))
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid("Instance overlay-work overflow".into()));
        };
        if self.objects > MAX_OBJECTS || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects or geometry-work limits".into(),
            ));
        }
        self.work = work;
        overlays::check_pose(original).map_err(EditError::Invalid)?;
        let mut entity = self.runtime_helper(tx, original, graph, owner, relative, transforms)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            overlays::transform(&mut entity, *transform)?;
        }
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        let generated = entity.id;
        tx.add_entity(entity)?;
        self.stats.overlays += 1;
        Ok(generated)
    }

    fn cubemap(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<u32, EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        self.objects = self.objects.saturating_add(1);
        let bytes = original
            .properties
            .iter()
            .try_fold(0_usize, |bytes, (key, value)| {
                bytes.checked_add(key.len())?.checked_add(value.len())
            });
        let work = bytes
            .and_then(|bytes| bytes.checked_mul(transforms.len() + 1))
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid("Instance entity-work overflow".into()));
        };
        if self.objects > MAX_OBJECTS || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects or geometry-work limits".into(),
            ));
        }
        self.work = work;
        cubemaps::point(original).map_err(EditError::Invalid)?;
        let mut entity = original.clone();
        entity.id = tx.new_object_id()?;
        if !self.purpose.is_collapse() {
            entity.editor = None;
        }
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            let point = cubemaps::point(&entity).map_err(EditError::Invalid)?;
            let point = map_core::transform::transform_point(point, *transform)?;
            entity
                .properties
                .set("origin", source_formats::vmf::format_vec3(point));
            cubemaps::point(&entity).map_err(EditError::Invalid)?;
        }
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        let generated = entity.id;
        tx.add_entity(entity)?;
        self.stats.cubemaps += 1;
        Ok(generated)
    }

    fn occluder(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        graph: &runtime::Graph<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        let Some(shape) = occluders::shape(original).map_err(EditError::Invalid)? else {
            return Ok(());
        };
        self.objects = self.objects.saturating_add(1 + shape.brushes);
        self.sides = self.sides.saturating_add(shape.sides);
        let property_bytes = runtime::field_bytes(original);
        let work = original
            .solids
            .iter()
            .filter(|solid| !solid.hidden)
            .try_fold(0_usize, |work, solid| {
                let geometry_work = solid
                    .sides
                    .len()
                    .checked_pow(3)?
                    .checked_mul(transforms.len().checked_mul(2)?.checked_add(1)?)?;
                work.checked_add(geometry_work)
            })
            .and_then(|work| {
                let field_work = property_bytes?.checked_mul(transforms.len() + 1)?;
                work.checked_add(field_work)
            })
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid(
                "Instance expansion geometry-work overflow".into(),
            ));
        };
        if self.objects > MAX_OBJECTS || self.sides > MAX_SIDES || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects, sides or geometry-work limits".into(),
            ));
        }
        self.work = work;
        occluders::check_pose(original, self.control).map_err(EditError::Invalid)?;
        let mut entity = self.runtime_helper(tx, original, graph, owner, relative, transforms)?;
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        for original_solid in original.solids.iter().filter(|solid| !solid.hidden) {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            let mut solid = original_solid.clone();
            solid.id = tx.new_object_id()?;
            if !self.purpose.is_collapse() {
                solid.editor = None;
            }
            self.record_origin(
                format!("solid:{}", solid.id),
                (owner, relative.to_owned(), original_solid.id, None),
            )?;
            for side in &mut solid.sides {
                self.control.checkpoint().map_err(EditError::Invalid)?;
                let original_side = side.id;
                side.id = tx.new_side_id()?;
                self.record_origin(
                    format!("side:{}", side.id),
                    (
                        owner,
                        relative.to_owned(),
                        original_side,
                        Some(original_solid.id),
                    ),
                )?;
            }
            entity.solids.push(solid);
        }
        let generated = entity.id;
        let id = tx.add_entity(entity)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            edit::transform(tx, &[id], *transform)?;
            occluders::check_pose(tx.entity_mut(generated)?, self.control)
                .map_err(EditError::Invalid)?;
        }
        self.stats.occluders += 1;
        Ok(())
    }

    fn prepare_materials(&mut self, fs: &'a GameFs) {
        if self.materials.is_none() {
            let sources = self.purpose.material_sources();
            self.materials = Some(crate::materials::Materials::with_build_sources(
                fs,
                crate::materials::Requirements::GeometrySemantics,
                &sources,
            ));
            self.material_sources = Some(sources);
        }
    }

    fn bound_surfaces(&mut self, template: &Vmf, effective: &Vmf) -> Result<(), String> {
        fn surfaces(vmf: &Vmf) -> impl Iterator<Item = &Solid> {
            vmf.world
                .solids
                .iter()
                .chain(
                    vmf.entities
                        .iter()
                        .filter(|e| {
                            !e.hidden
                                && (map_core::brush::is_detail(e)
                                    || occluders::is_helper(e)
                                    || visclusters::is_helper(e))
                        })
                        .flat_map(|e| &e.solids),
                )
                .filter(|s| !s.hidden)
        }
        let original = surfaces(template)
            .flat_map(|s| &s.sides)
            .map(|s| (s.id, &s.material))
            .collect::<BTreeMap<_, _>>();
        for solid in surfaces(effective) {
            for side in &solid.sides {
                if let Some(before) = original.get(&side.id)
                    && **before != side.material
                {
                    self.check_bound_material(side).map_err(|error| {
                        format!(
                            "Child brush {} side {} cannot use material binding {}. {error}",
                            solid.id, side.id, before
                        )
                    })?;
                }
            }
        }
        Ok(())
    }

    fn check_bound_material(&mut self, side: &source_formats::vmf::Side) -> Result<(), String> {
        use source_formats::bsp::contents;

        self.control.checkpoint()?;
        let Some((fs, shadows)) = self.purpose.materials() else {
            if self.purpose.is_collapse() {
                return Err("Collapsing brush material bindings requires mounted materials".into());
            }
            return Ok(());
        };
        self.prepare_materials(fs);
        let materials = self.materials.as_mut().unwrap();
        let index = materials.load(&side.material)?;
        let info = materials.get(index);
        if !info.unsupported_flags.is_empty() {
            return Err(format!(
                "Material {} has unsupported compile flags {}",
                info.name,
                info.unsupported_flags.join(", ")
            ));
        }
        if info.contents & (contents::ORIGIN | contents::AREAPORTAL) != 0 {
            return Err(
                "World, detail and visibility helper material bindings cannot use origin or areaportal contents"
                    .into(),
            );
        }
        if side.displacement.is_some()
            && let Err(error) = map_core::displacement::native::validate_material(
                info.draws,
                info.contents,
                info.surface,
            )
        {
            if !shadows {
                return Err(error);
            }
            let sources = self.material_sources.as_ref().unwrap();
            self.terrain_materials
                .get_or_insert_with(|| crate::map::terrain::MaterialPolicy::new(sources))
                .validate(index, info, self.control)?;
        }
        Ok(())
    }

    fn brush_model(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        graph: &runtime::Graph<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        let Some(shape) = brush_models::shape(original).map_err(EditError::Invalid)? else {
            return Ok(());
        };
        let classname = brush_models::classname(original).ok_or_else(|| {
            EditError::Invalid("Child brush model has no admitted classname".into())
        })?;
        if crate::water_analog::WaterBox::for_class(classname).is_some()
            && transforms.iter().any(|transform| {
                let r = transform.rotation;
                r.x % 360.0 != 0.0 || r.y % 360.0 != 0.0 || r.z % 90.0 != 0.0
            })
        {
            return Err(EditError::Invalid(format!(
                "Child {classname} needs upright instances with yaw in multiples of 90 degrees"
            )));
        }
        let portal = brush_models::portal_class(original).is_some();
        let rotation =
            brush_models::initial_rotation(original, classname).map_err(EditError::Invalid)?;
        let placement = brush_models::Placement::new(
            original,
            classname,
            graph,
            transforms,
            rotation.is_some(),
        )
        .map_err(EditError::Invalid)?;
        let native_pose = placement.native && self.purpose.materials().is_some();
        let preview_pose = native_pose && matches!(self.purpose, PreparationPurpose::Preview(..));
        let lower_pose = self.purpose.materials().is_some() && rotation.is_some() && !native_pose;
        let bake_pose = lower_pose || preview_pose;
        self.objects = self.objects.saturating_add(1 + shape.brushes);
        self.sides = self.sides.saturating_add(shape.sides);
        let property_bytes = runtime::field_bytes(original);
        let work = transforms
            .len()
            .checked_mul(2)
            .and_then(|poses| {
                poses.checked_add(if self.purpose.materials().is_some() {
                    2
                } else {
                    1
                })
            })
            .and_then(|poses| poses.checked_add(2 * usize::from(bake_pose)))
            .and_then(|poses| shape.geometry_work.checked_mul(poses))
            .and_then(|geometry| {
                let geometry = if bake_pose {
                    geometry.checked_add(shape.sides.checked_mul(8)?)?
                } else {
                    geometry
                };
                let field_bytes =
                    property_bytes?.checked_add(if self.purpose.materials().is_some() {
                        MAX_FIELD_BYTES
                    } else {
                        0
                    })?;
                let fields = field_bytes.checked_mul(transforms.len() + 1)?;
                geometry.checked_add(fields)
            })
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid(
                "Instance expansion geometry-work overflow".into(),
            ));
        };
        if self.objects > MAX_OBJECTS || self.sides > MAX_SIDES || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects, sides or geometry-work limits".into(),
            ));
        }
        self.work = work;
        let mut source = Entity::new(original.id, classname);
        source.properties = original.properties.clone();
        source.connections = original.connections.clone();
        source
            .solids
            .try_reserve_exact(shape.brushes)
            .map_err(|_| EditError::Invalid("Cannot reserve child brush-model solids".into()))?;
        for solid in original.solids.iter().filter(|solid| !solid.hidden) {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            source.solids.push(solid.clone());
        }
        brush_models::check_source(&source, self.control).map_err(EditError::Invalid)?;
        let origins = if let Some((fs, brush_texture_shadows)) = self.purpose.materials() {
            self.prepare_materials(fs);
            let mut plan = brush_models::plan_origin(
                self.materials.as_mut().unwrap(),
                &source,
                self.control,
                brush_texture_shadows,
                self.material_sources.as_ref().unwrap(),
                &mut self.checked_cutouts,
            )
            .map_err(EditError::Invalid)?;
            if let Some(custody) = self
                .files
                .get(relative)
                .and_then(|known| known.as_ref().ok())
                .and_then(|child| child.ordering.origin_custody(original.id))
            {
                plan.position = Some(
                    validate_origin_custody(&source, &plan, custody).map_err(EditError::Invalid)?,
                );
            }
            (!portal).then_some(plan)
        } else {
            None
        };
        let mut entity = Entity::new(tx.new_object_id()?, classname);
        entity.properties = source.properties;
        entity.connections = source.connections;
        if portal && lower_pose {
            entity.properties.set("angles", "0 0 0");
        }
        self.name(
            &mut entity,
            original,
            entities::Kind::Runtime,
            graph,
            owner,
            relative,
            transforms,
        )?;
        if self.purpose.is_collapse() {
            entity.editor = original.editor.clone();
        }
        if let Some(origins) = &origins
            && (!origins.volumes.is_empty() || entity.properties.get("origin").is_none())
        {
            entity.properties.remove("origin");
            entity.properties.set(
                "origin",
                source_formats::vmf::format_vec3(origins.position.unwrap_or(DVec3::ZERO)),
            );
        }
        entity
            .solids
            .try_reserve_exact(shape.brushes)
            .map_err(|_| EditError::Invalid("Cannot reserve child brush-model solids".into()))?;
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        let mut retained_origins = Vec::new();
        for (position, mut solid) in source.solids.into_iter().enumerate() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            let original_id = solid.id;
            solid.id = tx.new_object_id()?;
            if !self.purpose.is_collapse() {
                solid.editor = None;
            }
            self.record_origin(
                format!("solid:{}", solid.id),
                (owner, relative.to_owned(), original_id, None),
            )?;
            for side in &mut solid.sides {
                self.control.checkpoint().map_err(EditError::Invalid)?;
                let original_side = side.id;
                side.id = tx.new_side_id()?;
                self.record_origin(
                    format!("side:{}", side.id),
                    (owner, relative.to_owned(), original_side, Some(original_id)),
                )?;
            }
            if origins
                .as_ref()
                .is_some_and(|origins| origins.volumes.contains(&original_id))
            {
                let mut validation = Document::empty();
                validation
                    .edit("validate consumed instance origin", |tx| {
                        let id = tx.add_solid(solid)?;
                        for transform in transforms.iter().rev() {
                            self.control.checkpoint().map_err(EditError::Invalid)?;
                            edit::transform(tx, &[id], *transform)?;
                            let ObjectId::Solid(id) = id else {
                                unreachable!()
                            };
                            checked_solid_geometry_controlled(tx.solid_mut(id)?, self.control)
                                .map_err(EditError::Invalid)?;
                        }
                        Ok(())
                    })
                    .map_err(|error| {
                        EditError::Invalid(format!("Consumed origin solid {original_id}: {error}"))
                    })?;
                if self.purpose.is_collapse() {
                    let [solid]: [Solid; 1] =
                        validation.into_vmf().world.solids.try_into().map_err(|_| {
                            EditError::Invalid(
                                "Origin validation did not preserve its source brush".into(),
                            )
                        })?;
                    retained_origins.push((position, solid));
                }
                continue;
            }
            entity.solids.push(solid);
        }
        let source_bounds = if origins.is_some() {
            let bounds =
                brush_models::check_pose(&entity, self.control).map_err(EditError::Invalid)?;
            if let Some(rotation) = rotation {
                if native_pose {
                    bounds
                        .check_rotation(rotation)
                        .map_err(EditError::Invalid)?;
                } else {
                    brush_models::lower_initial_pose(&mut entity, rotation, self.control)
                        .map_err(EditError::Invalid)?;
                }
            }
            Some(bounds)
        } else {
            None
        };
        let mut placed_bounds = source_bounds;
        let mut placed_rotation = rotation.unwrap_or(glam::DMat3::IDENTITY);
        let generated = entity.id;
        let id = tx.add_entity(entity)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            if native_pose {
                let (movement, pivot) = placement.body_transform(
                    tx.entity_mut(generated)?,
                    *transform,
                    &mut placed_rotation,
                )?;
                edit::transform(tx, &[id], movement)?;
                tx.entity_mut(generated)?
                    .properties
                    .set("origin", source_formats::vmf::format_vec3(pivot));
            } else {
                edit::transform(tx, &[id], *transform)?;
            }
            let entity = tx.entity_mut(generated)?;
            if origins.is_some() {
                let bounds =
                    brush_models::check_pose(entity, self.control).map_err(EditError::Invalid)?;
                if native_pose {
                    bounds
                        .check_rotation(placed_rotation)
                        .map_err(EditError::Invalid)?;
                }
                placed_bounds = Some(bounds);
            } else {
                brush_models::check_source(entity, self.control).map_err(EditError::Invalid)?;
            }
        }
        brush_models::transform_motion(
            tx.entity_mut(generated)?,
            classname,
            &placement,
            source_bounds.zip(placed_bounds),
        )
        .map_err(EditError::Invalid)?;
        if native_pose {
            let entity = tx.entity_mut(generated)?;
            if let Some(rotation) = placement
                .resolved_rotation(classname, entity)
                .map_err(EditError::Invalid)?
            {
                if preview_pose {
                    brush_models::lower_initial_pose(entity, rotation, self.control)
                        .map_err(EditError::Invalid)?;
                } else if let Some(bounds) = placed_bounds {
                    bounds
                        .check_rotation(rotation)
                        .map_err(EditError::Invalid)?;
                }
            }
        }
        let mut retained_ids = BTreeSet::new();
        for (position, solid) in retained_origins {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            retained_ids.insert(solid.id);
            tx.entity_mut(generated)?.solids.insert(position, solid);
        }
        if !retained_ids.is_empty() {
            names::charge(
                &mut self.work,
                shape
                    .geometry_work
                    .saturating_add(shape.sides.saturating_mul(8)),
                self.control,
            )
            .map_err(EditError::Invalid)?;
            let (_, shadows) = self.purpose.materials().unwrap();
            let volumes = collapse::retained_origins(
                self.materials.as_mut().unwrap(),
                tx.entity_mut(generated)?,
                &retained_ids,
                self.control,
                shadows,
                self.material_sources.as_ref().unwrap(),
                &mut self.checked_cutouts,
            )
            .map_err(EditError::Invalid)?
            .into_iter()
            .collect::<Vec<_>>();
            let fingerprint =
                map_core::instance_order::origin_fingerprint(tx.entity_mut(generated)?, &volumes)
                    .map_err(EditError::Invalid)?;
            names::charge(
                &mut self.work,
                fingerprint.len() + volumes.len(),
                self.control,
            )
            .map_err(EditError::Invalid)?;
            self.placed
                .origin_custody
                .push(map_core::instance_order::OriginCustody {
                    entity: generated,
                    volumes,
                    fingerprint,
                });
        }
        if portal {
            self.stats.areaportals += 1;
        } else {
            self.stats.brush_models += 1;
        }
        if !self.purpose.is_collapse() {
            self.stats.consumed_origin_brushes +=
                origins.as_ref().map_or(0, |origins| origins.volumes.len());
        }
        Ok(())
    }

    fn viscluster(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        let original_solids =
            crate::visclusters::source_solids(original).map_err(EditError::Invalid)?;
        if original_solids.is_empty() {
            return Ok(());
        }
        self.objects = self.objects.saturating_add(original_solids.len() + 1);
        self.sides = self
            .sides
            .saturating_add(original_solids.iter().map(|solid| solid.sides.len()).sum());
        let property_bytes = original
            .properties
            .iter()
            .try_fold(0_usize, |bytes, (key, value)| {
                bytes.checked_add(key.len())?.checked_add(value.len())
            });
        let work = original_solids
            .iter()
            .try_fold(0_usize, |work, solid| {
                let transforms = solid
                    .sides
                    .len()
                    .checked_pow(3)?
                    .checked_mul(transforms.len())?;
                work.checked_add(transforms)
            })
            .and_then(|work| {
                let field_work = property_bytes?.checked_mul(transforms.len() + 1)?;
                work.checked_add(field_work)
            })
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid(
                "Instance expansion geometry-work overflow".into(),
            ));
        };
        if self.objects > MAX_OBJECTS || self.sides > MAX_SIDES || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects, sides or geometry-work limits".into(),
            ));
        }
        self.work = work;
        self.viscluster_pose(original)?;
        let mut entity = original.clone();
        entity.id = tx.new_object_id()?;
        if !self.purpose.is_collapse() {
            entity.editor = None;
        }
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        entity.solids.clear();
        for original_solid in original_solids {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            let mut solid = original_solid.clone();
            solid.id = tx.new_object_id()?;
            if !self.purpose.is_collapse() {
                solid.editor = None;
            }
            self.record_origin(
                format!("solid:{}", solid.id),
                (owner, relative.to_owned(), original_solid.id, None),
            )?;
            for side in &mut solid.sides {
                let original_side = side.id;
                side.id = tx.new_side_id()?;
                self.record_origin(
                    format!("side:{}", side.id),
                    (
                        owner,
                        relative.to_owned(),
                        original_side,
                        Some(original_solid.id),
                    ),
                )?;
            }
            entity.solids.push(solid);
        }
        let generated = entity.id;
        let id = tx.add_entity(entity)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            edit::transform(tx, &[id], *transform)?;
            self.viscluster_pose(tx.entity_mut(generated)?)?;
        }
        self.stats.visclusters += 1;
        Ok(())
    }

    fn count_geometry(&mut self, amount: usize) -> Result<(), EditError> {
        let work = self.work.checked_add(amount);
        self.work = work
            .filter(|&work| work <= MAX_GEOMETRY_WORK)
            .ok_or_else(|| {
                EditError::Invalid(
                    "Instance expansion exceeds its combined geometry-work limit".into(),
                )
            })?;
        Ok(())
    }

    fn viscluster_pose(&mut self, entity: &Entity) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        visclusters::check_pose(entity).map_err(EditError::Invalid)?;
        let solids = crate::visclusters::source_solids(entity).map_err(EditError::Invalid)?;
        if solids.is_empty() {
            return Err(EditError::Invalid(
                "Expanded viscluster has no visible brush".into(),
            ));
        }
        let mut hulls = crate::visclusters::HullBudget::default();
        for solid in solids {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            crate::visclusters::source_rules(entity, solid).map_err(EditError::Invalid)?;
            self.count_geometry(crate::visclusters::geometry_work(solid.sides.len()))?;
            let geometry = checked_solid_geometry_controlled(solid, self.control)
                .map_err(EditError::Invalid)?;
            self.count_geometry(crate::visclusters::point_work(&geometry))?;
            hulls.check(solid, &geometry).map_err(EditError::Invalid)?;
            self.control.checkpoint().map_err(EditError::Invalid)?;
        }
        Ok(())
    }

    fn entity(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        spec: EntitySpec<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<u32, EditError> {
        let kind = spec.kind;
        self.control.checkpoint().map_err(EditError::Invalid)?;
        self.objects = self.objects.saturating_add(1);
        let bytes = runtime::field_bytes(original);
        let work = bytes
            .and_then(|bytes| bytes.checked_mul(transforms.len() + 1))
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid("Instance entity-work overflow".into()));
        };
        if self.objects > MAX_OBJECTS || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects or geometry-work limits".into(),
            ));
        }
        self.work = work;
        let mut poses = Vec::new();
        if matches!(kind, entities::Kind::StaticProp) {
            poses.reserve(transforms.len() + 1);
            poses.push(props::check_pose(original).map_err(EditError::Invalid)?);
        } else {
            entities::check_pose(original, kind).map_err(EditError::Invalid)?;
        }
        let mut entity = original.clone();
        entity.id = tx.new_object_id()?;
        if !self.purpose.is_collapse() {
            entity.editor = None;
        }
        if matches!(kind, entities::Kind::LightingOrigin) {
            entity.properties.remove("angles");
            entity.properties.remove("angle");
        }
        let generated = entity.id;
        self.record_origin(
            format!("entity:{}", entity.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        self.name(
            &mut entity,
            original,
            kind,
            spec.graph,
            owner,
            relative,
            transforms,
        )?;
        let id = tx.add_entity(entity)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            edit::transform(tx, &[id], *transform)?;
            let ObjectId::Entity(entity) = id else {
                unreachable!()
            };
            if matches!(kind, entities::Kind::Runtime) {
                runtime::transform_fields(
                    tx.entity_mut(entity)?,
                    self.source.definitions(),
                    *transform,
                )?;
            }
            if matches!(kind, entities::Kind::StaticProp) {
                poses.push(props::check_pose(tx.entity_mut(entity)?).map_err(EditError::Invalid)?);
            } else {
                entities::check_pose(tx.entity_mut(entity)?, kind).map_err(EditError::Invalid)?;
            }
        }
        match kind {
            entities::Kind::Point => self.stats.point_lights += 1,
            entities::Kind::Spot => self.stats.spot_lights += 1,
            entities::Kind::Environment => self.stats.environment_lights += 1,
            entities::Kind::Fog => self.stats.fog_controllers += 1,
            entities::Kind::Sprite => self.stats.sprites += 1,
            entities::Kind::RuntimeProp => self.stats.runtime_props += 1,
            entities::Kind::Runtime => self.stats.runtime_entities += 1,
            entities::Kind::LightingOrigin => self.stats.lighting_origins += 1,
            entities::Kind::SpotlightTarget => self.stats.spotlight_targets += 1,
            entities::Kind::PlayerSpawn => self.stats.player_spawns += 1,
            entities::Kind::StaticProp => {
                self.stats.static_props += 1;
                let ObjectId::Entity(entity) = id else {
                    unreachable!()
                };
                self.placed.static_prop_poses.insert(entity, poses);
                if let Some(binding) = spec.binding {
                    names::charge(&mut self.work, 1, self.control).map_err(EditError::Invalid)?;
                    self.placed.static_prop_bindings.insert(entity, binding);
                }
            }
        }
        Ok(generated)
    }

    #[allow(clippy::too_many_arguments)]
    fn name(
        &mut self,
        entity: &mut Entity,
        original: &Entity,
        kind: entities::Kind,
        graph: &runtime::Graph<'_>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
    ) -> Result<(), EditError> {
        let Some(occurrence) = &self.current_occurrence else {
            return Ok(());
        };
        let named = self.names.apply(
            entity,
            kind,
            graph,
            occurrence,
            &mut self.work,
            self.control,
        );
        let scoped = named.map_err(|error| {
            let reason = EditError::Invalid(error.to_string());
            let error = error
                .within(format!("child {} {}", kind.label(), original.id))
                .within(instance(relative));
            let place = original.origin().and_then(|origin| {
                let mut outwards = transforms.iter().rev();
                let place = outwards.try_fold(origin, |place, transform| {
                    map_core::transform::transform_point(place, *transform)
                });
                place.ok()
            });
            let root = Some(format!("entity:{owner}"));
            let mut misnamed = Diagnostic::error(error.to_string(), root, place);
            misnamed.code = error.code();
            self.placed.misnamed = Some(misnamed);
            reason
        })?;
        if !scoped.is_empty() {
            self.placed.scoped_outputs.insert(entity.id, scoped);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn detail(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Entity,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
        mut local_sides: Option<&mut BTreeMap<u32, u32>>,
        mut displacement_sides: Option<&mut BTreeMap<u32, u32>>,
    ) -> Result<(), EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        self.objects = self.objects.saturating_add(1);
        if self.objects > MAX_OBJECTS {
            return Err(EditError::Invalid(
                "Instance detail owners exceed object limit".into(),
            ));
        }
        let properties = original
            .properties
            .iter()
            .try_fold(0usize, |total, (key, value)| {
                total.checked_add(key.len())?.checked_add(value.len())
            })
            .ok_or_else(|| EditError::Invalid("Instance detail property work overflow".into()))?;
        let work = properties
            .checked_mul(transforms.len() + 1)
            .ok_or_else(|| EditError::Invalid("Instance detail property work overflow".into()))?;
        names::charge(&mut self.work, work, self.control).map_err(EditError::Invalid)?;
        let mut entity = original.clone();
        if entity.properties.get("origin").is_some() {
            let mut origin = vector(&entity, "origin").map_err(EditError::Invalid)?;
            for transform in transforms.iter().rev() {
                self.control.checkpoint().map_err(EditError::Invalid)?;
                origin = map_core::transform::transform_point(origin, *transform)?;
                if origin.abs().max_element() > crate::map::MAX_COMPILE_COORD {
                    return Err(EditError::Invalid(
                        "Instance detail origin exceeds Source compile bounds".into(),
                    ));
                }
            }
            entity
                .properties
                .set("origin", source_formats::vmf::format_vec3(origin));
        }
        entity.properties.remove("classname");
        entity
            .properties
            .set("classname", map_core::brush::DETAIL_CLASS);
        entity.id = tx.new_object_id()?;
        entity.solids.clear();
        if !self.purpose.is_collapse() {
            entity.editor = None;
        }
        let generated = entity.id;
        self.record_origin(
            format!("entity:{generated}"),
            (owner, relative.to_owned(), original.id, None),
        )?;
        tx.add_entity(entity)?;
        for solid in original.solids.iter().filter(|solid| !solid.hidden) {
            self.solid(
                tx,
                solid,
                Some(generated),
                owner,
                relative,
                transforms,
                local_sides.as_deref_mut(),
                displacement_sides.as_deref_mut(),
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn solid(
        &mut self,
        tx: &mut Transaction<'_>,
        original: &Solid,
        detail_owner: Option<u32>,
        owner: u32,
        relative: &str,
        transforms: &[edit::Transform],
        local_sides: Option<&mut BTreeMap<u32, u32>>,
        mut displacement_sides: Option<&mut BTreeMap<u32, u32>>,
    ) -> Result<ObjectId, EditError> {
        self.control.checkpoint().map_err(EditError::Invalid)?;
        self.objects = self.objects.saturating_add(1);
        self.sides = self.sides.saturating_add(original.sides.len());
        let work = original
            .sides
            .len()
            .checked_pow(3)
            .and_then(|work| work.checked_mul(transforms.len()))
            .and_then(|work| self.work.checked_add(work));
        let Some(work) = work else {
            return Err(EditError::Invalid(
                "Instance expansion geometry-work overflow".into(),
            ));
        };
        if self.objects > MAX_OBJECTS || self.sides > MAX_SIDES || work > MAX_GEOMETRY_WORK {
            return Err(EditError::Invalid(
                "Instance expansion exceeds combined objects, sides or geometry-work limits".into(),
            ));
        }
        self.work = work;
        self.terrain
            .expanded(original, transforms.len(), self.control)
            .map_err(EditError::Invalid)?;
        let mut solid = original.clone();
        checked_placement_geometry(&solid, self.control, detail_owner.is_none())
            .map_err(EditError::Invalid)?;
        if local_sides.is_some() {
            cubemaps::charge_bindings(&mut self.work, original.sides.len() * 2, self.control)
                .map_err(EditError::Invalid)?;
        }
        if displacement_sides.is_some() {
            let sides = original
                .sides
                .iter()
                .filter(|side| side.displacement.is_some())
                .count();
            cubemaps::charge_side_bindings(&mut self.work, sides * 2, self.control, "overlay")
                .map_err(EditError::Invalid)?;
        }
        let mut local_sides = local_sides.filter(|_| {
            original
                .sides
                .iter()
                .all(|side| side.displacement.is_none())
        });
        solid.id = tx.new_object_id()?;
        if !self.purpose.is_collapse() {
            solid.editor = None;
        }
        self.record_origin(
            format!("solid:{}", solid.id),
            (owner, relative.to_owned(), original.id, None),
        )?;
        for side in &mut solid.sides {
            let original_side = side.id;
            side.id = tx.new_side_id()?;
            self.record_origin(
                format!("side:{}", side.id),
                (owner, relative.to_owned(), original_side, Some(original.id)),
            )?;
            if let Some(local_sides) = &mut local_sides {
                local_sides.insert(original_side, side.id);
            }
            if side.displacement.is_some()
                && let Some(displacement_sides) = &mut displacement_sides
            {
                displacement_sides.insert(original_side, side.id);
            }
        }
        if matches!(self.purpose, PreparationPurpose::Entities(_)) {
            return Ok(ObjectId::Solid(solid.id));
        }
        let id = tx.add_solid(solid)?;
        for transform in transforms.iter().rev() {
            self.control.checkpoint().map_err(EditError::Invalid)?;
            edit::transform(tx, &[id], *transform)?;
            let ObjectId::Solid(solid) = id else {
                unreachable!()
            };
            checked_placement_geometry(tx.solid_mut(solid)?, self.control, detail_owner.is_none())
                .map_err(EditError::Invalid)?;
        }
        if let Some(owner) = detail_owner {
            let map_core::Object::Solid(solid) = tx.remove(id)? else {
                unreachable!()
            };
            tx.entity_mut(owner)?.solids.push(solid);
            self.stats.detail_brushes += 1;
        } else {
            self.stats.world_brushes += 1;
        }
        Ok(id)
    }

    fn used(&self) -> Used {
        Used {
            work: self.work,
            objects: self.objects,
            sides: self.sides,
            terrain: self.terrain.clone(),
            stats: self.stats.clone(),
            occurrence_budget: self.occurrence_budget.clone(),
        }
    }

    fn keep_placed(&mut self) {
        let placed = std::mem::take(&mut self.placed);
        self.provenance.extend(placed.provenance);
        self.scoped_outputs.extend(placed.scoped_outputs);
        self.static_prop_poses.extend(placed.static_prop_poses);
        self.static_prop_bindings
            .extend(placed.static_prop_bindings);
        self.origin_custody.extend(placed.origin_custody);
        self.names.keep_placed();
    }

    /// Takes back what a root instance left behind that could not be placed. The
    /// other instances may use its share of the limits.
    fn take_back(&mut self, before: Used) -> Placed {
        let placed = std::mem::take(&mut self.placed);
        self.names.drop_placed();
        self.current_occurrence = None;
        let work = self.work.saturating_sub(before.work);
        self.wasted_work += work;
        self.wasted_terrain_work = self
            .wasted_terrain_work
            .saturating_add(self.terrain.work.saturating_sub(before.terrain.work));
        self.work = before.work;
        self.objects = before.objects;
        self.sides = before.sides;
        self.terrain = before.terrain;
        self.stats = before.stats;
        self.occurrence_budget = before.occurrence_budget;
        placed
    }

    /// Instances that cannot be used may not take any amount of time.
    fn check_wasted_work(&self) -> Result<(), String> {
        if self.wasted_work > MAX_WASTED_WORK || self.wasted_terrain_work > MAX_TERRAIN_GRID_WORK {
            return Err("Not looked into, because too many other instances cannot be used".into());
        }
        Ok(())
    }

    pub fn check_links(
        &mut self,
        vmf: &Vmf,
        unusable: Option<&mut names::Unusable>,
    ) -> Result<(), Diagnostic> {
        runtime::check_links(
            vmf,
            &self.provenance,
            Some(runtime::ScopedOutputs {
                indices: &self.scoped_outputs,
                partial_collapse: self.purpose.is_collapse() && requires_source(vmf),
            }),
            &mut self.work,
            self.control,
            unusable,
        )
    }

    pub fn finish(mut self) -> ExpandedSources {
        self.stats.terrain_patches = self.terrain.patches;
        self.stats.terrain_vertices = self.terrain.vertices;
        let files = self.files.into_iter();
        let files = files
            .filter_map(|(path, known)| Some((path, known.ok()?)))
            .collect::<Vec<_>>();
        self.stats.files = files.len();
        self.stats.dependencies = files
            .iter()
            .map(|(path, child)| DependencyInfo {
                path: path.clone(),
                bytes: child.bytes,
                sha256: match self.purpose.changed_file() {
                    Some((file, text)) if file == path => {
                        use sha2::{Digest, Sha256};
                        format!("{:x}", Sha256::digest(text.as_bytes()))
                    }
                    _ => child.identity.sha256().unwrap().to_owned(),
                },
            })
            .collect();
        let ordering = files
            .iter()
            .map(|(path, child)| (path.clone(), Arc::clone(&child.ordering)))
            .collect();
        ExpandedSources {
            ordering,
            work: self.work,
            origin_custody: self.origin_custody,
            nested_counts: self.names.counts,
            stats: self.stats,
            provenance: self.provenance,
            occurrence_budget: self.occurrence_budget,
            static_prop_poses: self.static_prop_poses,
            static_prop_bindings: self.static_prop_bindings,
            material_sources: self.material_sources,
            files: files
                .into_iter()
                .map(|(path, child)| (path, child.identity.clone()))
                .collect(),
            refused_files: self.refused_files.into_iter().collect(),
            missing_files: self.missing_files.into_iter().collect(),
            unusable_files: self.unusable_files.into_iter().collect(),
            has_unread_files: self.has_unread_files,
        }
    }
}

fn too_many_placements() -> String {
    format!("Instance expansion exceeds {MAX_INSTANCES} total helper occurrences")
}

fn instance(relative: &str) -> String {
    format!("Instance {relative}")
}

fn check_cycle(identity: &FileIdentity, ancestors: &[FileIdentity]) -> Result<(), String> {
    if ancestors
        .iter()
        .any(|ancestor| identity.same_file(ancestor))
    {
        return Err("This file leads back to itself through its instances".into());
    }
    Ok(())
}
