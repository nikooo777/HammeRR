use std::collections::BTreeMap;

use compiler::instances::{self, DependencyGuard, PreparedInstances};
use map_core::ObjectId;
use map_core::checks::{Location, Report, Severity};
use source_formats::vmf::{Entity, Solid, Vmf};

use super::Session;

const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;

pub(super) struct Scene<'a> {
    source: &'a Vmf,
    pub expanded: Option<PreparedInstances<'a>>,
    pub required: bool,
    /// Another copy of the map would need too much memory.
    pub is_too_large: bool,
    pub counts: &'a BTreeMap<u32, usize>,
}

fn admit_size(vmf: &Vmf) -> Result<(), String> {
    let control = compiler::Control::default();
    map_core::references::admit_snapshot_storage(vmf, MAX_SNAPSHOT_BYTES, &mut || {
        control.checkpoint()
    })
    .map(drop)
}

fn prepare(session: &Session) -> Result<PreparedInstances<'_>, compiler::Diagnostic> {
    let control = compiler::Control::default();
    let vmf = session.document.vmf();
    let error = |message| compiler::Diagnostic::error(message, None, None);
    let source = session
        .path
        .is_some()
        .then(|| session.instance_source(&control))
        .transpose()
        .map_err(error)?;
    let mut report = compiler::Report::default();
    let prepared = if session.game_error.is_none() {
        instances::resolve_for_checks(
            vmf,
            source.as_ref(),
            instances::PreviewMaterials {
                game: &session.game,
                brush_texture_shadows: session.compile_options().brush_texture_shadows,
            },
            &control,
            &mut report,
        )?
    } else {
        instances::resolve(vmf, source.as_ref(), &control, &mut report)?
    };
    if let Some(problem) = report
        .diagnostics
        .into_iter()
        .find(|d| d.level == compiler::Level::Error)
    {
        return Err(problem);
    }
    Ok(prepared)
}

impl<'a> Scene<'a> {
    pub fn new(
        session: &'a Session,
        counts: &'a BTreeMap<u32, usize>,
        report: &mut Report,
    ) -> Self {
        let source = session.document.vmf();
        let mut scene = Self {
            source,
            counts,
            expanded: None,
            required: instances::requires_source(source),
            is_too_large: false,
        };
        let prepared = if !scene.required {
            instances::parameter_declaration(source).map(|_| None)
        } else if let Err(error) = admit_size(source) {
            scene.is_too_large = map_core::references::is_too_large_to_copy(source);
            Err(compiler::Diagnostic::error(error, None, None))
        } else {
            prepare(session).map(Some)
        };
        match prepared {
            Ok(prepared) => scene.expanded = prepared,
            Err(problem) => {
                let object = problem
                    .object
                    .as_deref()
                    .and_then(|id| crate::identity::parse_id(id).ok())
                    .filter(
                        |id| matches!(id, ObjectId::Entity(key) if counts.get(key) == Some(&1)),
                    );
                let location = Location {
                    object,
                    path: problem.object.unwrap_or_else(|| "instances".into()),
                    ..Location::default()
                };
                let message = if scene.required {
                    format!(
                        "{} Child assets and spawn clearance were not checked. Correct the source and run checks again.",
                        problem.message
                    )
                } else {
                    problem.message
                };
                report.add(Severity::Error, "instance_source", &location, message, None);
            }
        }
        scene
    }

    pub fn vmf(&self) -> &Vmf {
        self.expanded
            .as_ref()
            .map_or(self.source, PreparedInstances::vmf)
    }

    pub fn complete(&self) -> bool {
        !self.required || self.expanded.is_some()
    }

    pub fn child_entity(&self, entity: &Entity) -> Option<Location> {
        let prepared = self.expanded.as_ref()?;
        let (owner, _, original) = prepared.entity_origin(entity.id)?;
        let route = prepared.entity_occurrence(entity.id)?.label();
        Some(Location {
            object: Some(ObjectId::Entity(owner)),
            path: format!("{route} / entity:{original}"),
            position: entity.origin().filter(|v| v.is_finite()),
            ..Location::default()
        })
    }

    fn brush_origin(&self, side: u32) -> Option<(Location, u32)> {
        let prepared = self.expanded.as_ref()?;
        let (owner, _, solid, original) = prepared.face_origin(side)?;
        let route = prepared.face_occurrence(side)?.label();
        Some((
            Location {
                object: Some(ObjectId::Entity(owner)),
                path: format!("{route} / solid:{solid}"),
                ..Location::default()
            },
            original,
        ))
    }

    pub fn child_face(&self, side: u32) -> Option<Location> {
        let (mut location, original) = self.brush_origin(side)?;
        location.path.push_str(&format!(" / side:{original}"));
        Some(location)
    }

    pub fn child_brush(&self, solid: &Solid) -> Option<Location> {
        self.brush_origin(solid.sides.first()?.id)
            .map(|(location, _)| location)
    }

    pub fn dependencies(&self, report: &mut Report) -> Option<DependencyGuard> {
        let guard = self.expanded.as_ref()?.dependencies()?;
        if let Err(error) = guard.verify(&compiler::Control::default()) {
            report.add(
                Severity::Error,
                "instance_source",
                &Location::default(),
                format!("Instance sources changed during checks: {error}. Run checks again."),
                None,
            );
        }
        Some(guard.clone())
    }
}
