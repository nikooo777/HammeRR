use std::collections::{BTreeMap, BTreeSet};

use compiler::instances::StaticPropPose;
use map_core::checks::{Location, Report, Severity};
use source_formats::vmf::{Entity, Side};
use source_formats::vmt::material_path;

use super::super::portable_maps::Collection;
use super::{Session, instances::Scene, props, spawns};

pub(super) struct Checks<'a> {
    session: &'a Session,
    collection: Collection<'a>,
    props: props::Checks,
    geometry: spawns::Geometry<'a>,
    models: BTreeSet<String>,
    materials: BTreeSet<String>,
    material_errors: BTreeMap<String, Option<String>>,
}

impl<'a> Checks<'a> {
    pub fn new(
        session: &'a Session,
        scene: &'a Scene<'_>,
        materials: BTreeSet<String>,
        models: BTreeSet<String>,
        report: &mut Report,
    ) -> Self {
        let mut collection = Collection::mounted(&session.game, session.map_script_source());
        collection.check_world(session.document.vmf(), report);
        Self {
            session,
            collection,
            props: props::Checks::default(),
            geometry: spawns::Geometry::new(scene, &session.game),
            models,
            materials,
            material_errors: BTreeMap::new(),
        }
    }

    pub fn children(&mut self, scene: &Scene<'_>, report: &mut Report) {
        let Some(prepared) = &scene.expanded else {
            return;
        };
        for entity in &prepared.vmf().entities {
            if let Some(location) = scene.child_entity(entity) {
                self.entity(
                    entity,
                    &location,
                    prepared.static_prop_poses(entity.id).unwrap_or_default(),
                    report,
                );
            }
        }
        for side in prepared.vmf().solids().flat_map(|s| &s.sides) {
            if let Some(location) = scene.child_face(side.id) {
                self.face(side, &location, report);
            }
        }
    }

    pub fn entity(
        &mut self,
        entity: &Entity,
        location: &Location,
        poses: &[StaticPropPose],
        result: &mut Report,
    ) {
        let classname = entity.classname().unwrap_or_default();
        let mut missing_model = false;
        if let Some(model) = entity
            .properties
            .get("model")
            .filter(|value| !value.is_empty() && !value.starts_with('*'))
        {
            let normalized = source_formats::gamefs::asset_relative(model);
            let studio = self
                .session
                .definitions
                .class(classname)
                .and_then(|class| class.property("model"))
                .is_some_and(|property| property.kind == "studio");
            if (studio || model.to_ascii_lowercase().ends_with(".mdl"))
                && !normalized.is_ok_and(|path| self.models.contains(&path))
            {
                missing_model = true;
                let mut model_location = location.clone();
                model_location.property = Some("model".into());
                result.add(
                    Severity::Warning,
                    "missing_model",
                    &model_location,
                    format!("Model {model:?} was not found on the game search path."),
                    None,
                );
            }
        }
        self.collection.check_entity(
            entity,
            &self.session.definitions,
            missing_model,
            location,
            result,
        );
        if !missing_model && !entity.hidden {
            self.props
                .inspect(&mut self.geometry, entity, location, poses, result);
        }
    }

    pub fn face(&mut self, side: &Side, location: &Location, result: &mut Report) {
        if side.material.trim().is_empty() {
            return;
        }
        let path = material_path(&side.material);
        if !self.materials.contains(&path) {
            result.add(
                Severity::Warning,
                "missing_material",
                location,
                format!(
                    "Material {:?} was not found on the game search path.",
                    side.material
                ),
                None,
            );
        } else if let Some(error) = self.material_errors.entry(path).or_insert_with_key(|path| {
            let error =
                render::materials::MaterialInfo::load(&self.session.game, &side.material).error;
            if error.is_none() {
                self.collection.check_face(path, location, result);
            }
            error
        }) {
            result.add(
                Severity::Error,
                "invalid_material",
                location,
                error.clone(),
                None,
            );
        }
    }

    pub fn finish(self, report: &mut Report) -> spawns::Geometry<'a> {
        self.collection.finish_checks(report);
        self.geometry
    }
}
