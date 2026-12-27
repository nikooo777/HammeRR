use std::collections::BTreeMap;
use std::path::PathBuf;

use compiler::instances::{self, DependencyGuard, PreparedInstances};
use compiler::sky_region::{self, SourceModel};
use map_core::ObjectId;
use serde_json::{Value, json};
use source_formats::vmf::Vmf;

use super::{MAX_PROVENANCE_ROWS, Request, Session, bounded, snapshot};
use crate::identity::id_string;

const GUARD_AND_REPORT_BYTES: usize = 4 * 1024 * 1024;
const ORIGIN_BYTES: usize = instances::MAX_FIELD_BYTES + 256;
const PROP_POSE_BYTES: usize =
    2 * (instances::MAX_EXPANSION_DEPTH + 1) * size_of::<instances::StaticPropPose>()
        + instances::MAX_FIELD_BYTES
        + 256;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Settings {
    path: Option<PathBuf>,
    saved: u64,
    definitions: u64,
    brush_texture_shadows: bool,
}

impl Settings {
    pub(super) fn capture(session: &Session) -> Self {
        Self {
            path: session.path.clone(),
            saved: session.history_save_serial,
            definitions: session.definitions_serial(),
            brush_texture_shadows: session.compile_options().brush_texture_shadows,
        }
    }

    pub(super) fn current(&self, session: &Session) -> bool {
        self.path == session.path
            && self.saved == session.history_save_serial
            && self.definitions == session.definitions_serial()
            && self.brush_texture_shadows == session.compile_options().brush_texture_shadows
    }
}

pub(super) struct Assembly<'a> {
    source: &'a Vmf,
    expanded: Option<PreparedInstances<'a>>,
    owners: BTreeMap<ObjectId, u32>,
    stats: Value,
    pub(super) reservation: usize,
}

fn problem(diagnostic: compiler::Diagnostic) -> String {
    match diagnostic.object {
        Some(id) => format!("3D sky instance {id}: {}", diagnostic.message),
        None => format!("3D sky instances: {}", diagnostic.message),
    }
}

impl<'a> Assembly<'a> {
    pub(super) fn prepare(request: &'a Request) -> Result<Self, String> {
        let mut assembly = Self {
            source: &request.vmf,
            expanded: None,
            owners: BTreeMap::new(),
            stats: Value::Null,
            reservation: 0,
        };
        let Some(location) = &request.location else {
            return Ok(assembly);
        };
        let settings = request
            .key
            .instances
            .as_ref()
            .ok_or("Missing instance settings")?;
        let control = &request.control;
        let source = location
            .clone()
            .hydrate(control)
            .map_err(|error| format!("3D sky instance parent changed: {error}"))?;
        let mut report = compiler::Report::default();
        let prepared = instances::resolve_for_preview(
            &request.vmf,
            Some(&source),
            instances::PreviewMaterials {
                game: &request.game,
                brush_texture_shadows: settings.brush_texture_shadows,
            },
            control,
            &mut report,
        )
        .map_err(problem)?;
        if report.has_errors() {
            return Err(report.preparation_error("3D sky instances", String::new()));
        }
        let guard = prepared
            .dependencies()
            .filter(|guard| guard.is_complete())
            .ok_or("3D sky preview requires complete instance dependencies")?;
        let stats = prepared
            .stats()
            .ok_or("Missing instance expansion statistics")?;
        let vmf = prepared.compilation_vmf()?;
        control.checkpoint()?;
        let expanded_bytes = snapshot::expanded_bytes(vmf)?;
        let origins = vmf.object_ids().count() + vmf.side_ids().count();
        assembly.reservation = expanded_bytes
            .checked_add(origins * ORIGIN_BYTES)
            .and_then(|bytes| bytes.checked_add(stats.static_props * PROP_POSE_BYTES))
            .and_then(|bytes| bytes.checked_add(prepared.occurrence_bytes()))
            .and_then(|bytes| bytes.checked_add(GUARD_AND_REPORT_BYTES))
            .and_then(|bytes| {
                bytes.checked_add(
                    usize::from(guard.tracks_materials())
                        * instances::MAX_PREVIEW_MATERIAL_METADATA,
                )
            })
            .ok_or("3D sky instance reservation overflow")?;
        for brush in prepared.generated_brushes().filter(|brush| !brush.detail) {
            control.checkpoint()?;
            assembly
                .owners
                .insert(ObjectId::Solid(brush.solid.id), brush.owner);
        }
        for entity in &vmf.entities {
            control.checkpoint()?;
            if let Some(owner) = prepared.root_entity(entity.id) {
                assembly.owners.insert(ObjectId::Entity(entity.id), owner);
            }
        }
        let mut warnings = report
            .diagnostics
            .into_iter()
            .filter(|d| d.level == compiler::Level::Warning);
        assembly.stats = json!(stats);
        assembly.stats["warnings"] = warnings
            .by_ref()
            .take(MAX_PROVENANCE_ROWS)
            .map(|d| json!({"object":d.object, "message":bounded(&d.message)}))
            .collect();
        assembly.stats["warnings_truncated"] = warnings.next().is_some().into();
        assembly.expanded = Some(prepared);
        Ok(assembly)
    }

    pub(super) fn vmf(&self) -> &Vmf {
        self.expanded
            .as_ref()
            .map_or(self.source, PreparedInstances::vmf)
    }

    pub(super) fn region(&self, request: &Request) -> Result<sky_region::Region, String> {
        let include = |id| request.included.contains(&self.owner(id));
        let camera = request.key.camera;
        let game = &request.game;
        let control = &request.control;
        match &self.expanded {
            Some(prepared) => {
                sky_region::resolve_instances_controlled(prepared, game, camera, include, control)
            }
            None => sky_region::resolve_controlled(self.source, game, camera, include, control),
        }
    }

    pub(super) fn into_sources(self) -> (Value, Option<DependencyGuard>) {
        let dependencies = self
            .expanded
            .as_ref()
            .and_then(PreparedInstances::dependencies)
            .cloned();
        (self.stats, dependencies)
    }

    pub(super) fn owner(&self, id: ObjectId) -> ObjectId {
        self.owners.get(&id).copied().map_or(id, ObjectId::Entity)
    }

    pub(super) fn side_row(&self, owner: ObjectId, solid: u32, side: u32) -> Result<Value, String> {
        let Some(outer) = self.owners.get(&owner) else {
            return Ok(json!({"owner":id_string(owner),"solid":solid,"side":side}));
        };
        let prepared = self
            .expanded
            .as_ref()
            .ok_or("Missing expanded 3D sky geometry")?;
        let (_, _, child_solid, child_side) = prepared
            .face_origin(side)
            .filter(|(root, ..)| root == outer)
            .ok_or("3D sky instance lost child face provenance")?;
        let occurrence = prepared
            .face_occurrence(side)
            .ok_or("3D sky instance lost child face occurrence")?;
        let mut row = json!({"owner":format!("entity:{outer}"),"solid":child_solid,"side":child_side,
            "assembled_owner":id_string(owner),"assembled_solid":solid,"assembled_side":side,
            "occurrence":occurrence.as_ref()});
        if let ObjectId::Entity(id) = owner {
            let (_, _, child) = prepared
                .entity_origin(id)
                .ok_or("3D sky instance lost child detail provenance")?;
            row["child_entity"] = child.into();
        }
        Ok(row)
    }

    pub(super) fn model_row(&self, source: &SourceModel) -> Result<Value, String> {
        let entity = ObjectId::Entity(source.entity);
        let mut row = json!({"entity":id_string(self.owner(entity)),"model":&source.model,"skin":source.skin});
        if let Some(prepared) = &self.expanded
            && let Some((_, _, child)) = prepared.entity_origin(source.entity)
        {
            let occurrence = prepared
                .entity_occurrence(source.entity)
                .ok_or("3D sky instance lost child model occurrence")?;
            row["child_entity"] = child.into();
            row["assembled_entity"] = id_string(entity).into();
            row["occurrence"] = json!(occurrence.as_ref());
        }
        Ok(row)
    }
}
