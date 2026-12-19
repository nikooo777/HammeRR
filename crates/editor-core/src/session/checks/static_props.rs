use std::collections::BTreeMap;
use std::rc::Rc;

use compiler::instances::StaticPropPose;
use compiler::static_props;
use glam::{DAffine3, DVec3};
use map_core::checks::{Location, Report, Severity};
use source_formats::bsp::{self, StaticProps};
use source_formats::gamefs::GameFs;
use source_formats::mdl::{self, ModelHeader};
use source_formats::model::{CollisionContents, ConvexHull};
use source_formats::vmf::Entity;

use super::spawns::PLAYER_BLOCKING_CONTENTS;

const READ_BUDGET: usize = 256 * 1024 * 1024;

struct Model {
    header: ModelHeader,
    contents: Result<CollisionContents, String>,
}

pub(super) struct Collision {
    bounds: [DVec3; 2],
    pub hulls: Vec<ConvexHull>,
}

pub(super) struct Collider {
    pub path: String,
    pub mins: DVec3,
    pub maxs: DVec3,
    pub physics: Option<(DAffine3, Rc<Collision>)>,
}

#[derive(Default)]
pub(super) struct Checks {
    models: BTreeMap<String, Result<Model, String>>,
    physics: BTreeMap<String, Result<Rc<Collision>, String>>,
    bytes: usize,
    count: usize,
    pub colliders: Vec<Collider>,
}

fn read(game: &GameFs, path: &str, limit: usize, bytes: &mut usize) -> Result<Vec<u8>, String> {
    let remaining = READ_BUDGET - *bytes;
    let data = game
        .read_limited(path, remaining.min(limit))
        .map_err(|e| format!("{path} ({} check bytes left): {e}", remaining))?
        .ok_or_else(|| format!("{path} is missing"))?;
    *bytes += data.len();
    Ok(data)
}

fn model(game: &GameFs, path: &str, bytes: &mut usize) -> Result<Model, String> {
    StaticProps::model_record(path).map_err(|e| e.to_string())?;
    let data = read(game, path, mdl::MAX_MODEL_BYTES, bytes)?;
    let header = ModelHeader::parse(&data).map_err(|e| format!("{path}: {e}"))?;
    if !header.is_static_prop() {
        return Err(format!("{path} was not compiled with $staticprop"));
    }
    for suffix in mdl::REQUIRED_MESH {
        let companion = format!("{}{suffix}", &path[..path.len() - 4]);
        if !game
            .contains(&companion)
            .map_err(|e| format!("{companion}: {e}"))?
        {
            return Err(format!("{companion} is missing"));
        }
    }
    Ok(Model {
        header,
        contents: CollisionContents::read(&data).map_err(|e| format!("{path}: {e}")),
    })
}

fn collision(
    game: &GameFs,
    path: &str,
    model: &Model,
    bytes: &mut usize,
) -> Result<Rc<Collision>, String> {
    let contents = model.contents.as_ref().map_err(Clone::clone)?;
    let phy = format!("{}.phy", &path[..path.len() - 4]);
    let data = read(game, &phy, bsp::MAX_PHYSICS_BYTES, bytes)?;
    let mut hulls = contents
        .trace_hulls(&data, model.header.checksum)
        .map_err(|e| format!("{phy}: {e}"))?;
    hulls.retain(|hull| hull.contents & PLAYER_BLOCKING_CONTENTS != 0);
    let mut min = DVec3::splat(f64::INFINITY);
    let mut max = DVec3::splat(f64::NEG_INFINITY);
    for vertex in hulls.iter().flat_map(|h| h.triangles.iter().flatten()) {
        min = min.min(vertex.as_dvec3());
        max = max.max(vertex.as_dvec3());
    }
    Ok(Rc::new(Collision {
        bounds: [min, max],
        hulls,
    }))
}

impl Checks {
    pub(super) fn inspect(
        &mut self,
        game: &GameFs,
        entity: &Entity,
        location: &Location,
        poses: &[StaticPropPose],
        report: &mut Report,
    ) {
        self.count += 1;
        if self.count > bsp::MAX_STATIC_PROPS {
            if self.count == bsp::MAX_STATIC_PROPS + 1 {
                report.add(
                    Severity::Warning,
                    "static_prop_unchecked",
                    location,
                    format!(
                        "More than {} visible static props. Remaining props were not checked.",
                        bsp::MAX_STATIC_PROPS
                    ),
                    None,
                );
            }
            return;
        }
        if let Err(reason) = self.check(game, entity, location, poses) {
            report.add(
                Severity::Warning,
                "static_prop_unchecked",
                location,
                format!(
                    "Static prop {}: {reason}. Spawn collision was not checked for this prop.",
                    location.path
                ),
                None,
            );
        }
    }

    fn check(
        &mut self,
        game: &GameFs,
        entity: &Entity,
        location: &Location,
        poses: &[StaticPropPose],
    ) -> Result<(), String> {
        let path = static_props::model_path(entity)?;
        if self.models.len() >= bsp::MAX_STATIC_PROP_MODELS && !self.models.contains_key(&path) {
            return Err("static-prop model dictionary limit exceeded".into());
        }
        let model = self
            .models
            .entry(path.clone())
            .or_insert_with(|| model(game, &path, &mut self.bytes))
            .as_ref()
            .map_err(Clone::clone)?;
        for pose in poses {
            pose.validate_model_bounds(model.header)?;
        }
        let prop = static_props::authored(entity, model.header)?;
        let pose = static_props::checked_transform(&prop, model.header)?;
        let ([min, max], physics) = match prop.solid {
            2 => (
                model
                    .header
                    .render_bounds()
                    .map(|p| DVec3::from_array(p.map(f64::from))),
                None,
            ),
            6 => {
                let collision = self
                    .physics
                    .entry(path.clone())
                    .or_insert_with(|| collision(game, &path, model, &mut self.bytes))
                    .clone()?;
                if collision.hulls.is_empty() {
                    return Ok(());
                }
                (collision.bounds, Some((pose, collision)))
            }
            _ => return Ok(()),
        };
        let center = pose.transform_point3((min + max) * 0.5);
        let half = pose.matrix3.abs() * ((max - min) * 0.5);
        self.colliders.push(Collider {
            path: if location.object == Some(map_core::ObjectId::Entity(entity.id)) {
                format!("entity:{}", entity.id)
            } else {
                location.path.clone()
            },
            mins: center - half,
            maxs: center + half,
            physics,
        });
        Ok(())
    }
}
