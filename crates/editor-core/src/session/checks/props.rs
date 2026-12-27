use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use compiler::instances::StaticPropPose;
use compiler::static_props;
use glam::{DAffine3, DVec3};
use map_core::checks::{Location, Report, Severity};
use source_formats::bsp::{self, StaticProps};
use source_formats::entity_resources::ModelUse;
use source_formats::gamefs::GameFs;
use source_formats::mdl::{self, ModelHeader};
use source_formats::model::{CollisionContents, ConvexHull};
use source_formats::vmf::Entity;

use super::spawns::{Geometry, PLAYER_BLOCKING_CONTENTS};

mod data;

const MAX_CHECKED_PROPS: usize = 2 * bsp::MAX_STATIC_PROPS;
const MAX_CHECKED_MODELS: usize = 2 * bsp::MAX_STATIC_PROP_MODELS;
const READ_BUDGET: usize = 256 * 1024 * 1024;

struct Model {
    header: ModelHeader,
    metadata: Result<data::Metadata, String>,
    collision: OnceCell<Result<Option<Rc<Collision>>, String>>,
    contents: Result<CollisionContents, String>,
}

pub(super) struct Collision {
    solids: usize,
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
    bases: data::Bases,
    static_paths: BTreeSet<String>,
    static_count: usize,
    bytes: usize,
    count: usize,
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

pub(in crate::session) fn verify_dynamic_prop_data(
    game: &GameFs,
    entity: &Entity,
) -> Result<(), String> {
    if !entity
        .classname()
        .is_some_and(|class| class.eq_ignore_ascii_case("prop_dynamic"))
    {
        return Ok(());
    }
    let path = static_props::model_path(entity)?;
    let mut bytes = 0;
    let model = read(game, &path, mdl::MAX_MODEL_BYTES, &mut bytes)?;
    let metadata = data::Metadata::read(&model).map_err(|error| format!("{path}: {error}"))?;
    data::Bases::default()
        .validate(game, ModelUse::Dynamic, &metadata, &mut bytes)
        .map_err(|error| format!("{path}: {error}"))
}

fn model(game: &GameFs, path: &str, bytes: &mut usize) -> Result<Model, String> {
    let data = read(game, path, mdl::MAX_MODEL_BYTES, bytes)?;
    let header = ModelHeader::parse(&data).map_err(|e| format!("{path}: {e}"))?;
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
        metadata: data::Metadata::read(&data),
        collision: OnceCell::new(),
        contents: CollisionContents::read(&data).map_err(|e| format!("{path}: {e}")),
    })
}

fn collision(
    game: &GameFs,
    path: &str,
    model: &Model,
    bytes: &mut usize,
) -> Result<Option<Rc<Collision>>, String> {
    let phy = format!("{}.phy", &path[..path.len() - 4]);
    if !game.contains(&phy).map_err(|e| format!("{phy}: {e}"))? {
        return Ok(None);
    }
    let contents = model.contents.as_ref().map_err(Clone::clone)?;
    let data = read(game, &phy, bsp::MAX_PHYSICS_BYTES, bytes)?;
    let (solids, mut hulls) = contents
        .trace_hulls(&data, model.header.checksum)
        .map_err(|e| format!("{phy}: {e}"))?;
    hulls.retain(|hull| hull.contents & PLAYER_BLOCKING_CONTENTS != 0);
    let mut min = DVec3::splat(f64::INFINITY);
    let mut max = DVec3::splat(f64::NEG_INFINITY);
    for vertex in hulls.iter().flat_map(|h| h.triangles.iter().flatten()) {
        min = min.min(vertex.as_dvec3());
        max = max.max(vertex.as_dvec3());
    }
    Ok(Some(Rc::new(Collision {
        solids,
        bounds: [min, max],
        hulls,
    })))
}

impl Checks {
    pub(super) fn inspect(
        &mut self,
        geometry: &mut Geometry<'_>,
        entity: &Entity,
        location: &Location,
        poses: &[StaticPropPose],
        report: &mut Report,
    ) {
        let class = entity.classname().unwrap_or_default().to_ascii_lowercase();
        let Some(usage) = ModelUse::prop(&class) else {
            return;
        };
        let code = if usage == ModelUse::Static {
            "static_prop_unchecked"
        } else {
            "runtime_prop_unchecked"
        };
        self.count += 1;
        if self.count > MAX_CHECKED_PROPS {
            if self.count == MAX_CHECKED_PROPS + 1 {
                report.add(Severity::Warning, "spawn_clearance_unchecked", location,
                    format!("More than {MAX_CHECKED_PROPS} visible props. Remaining props were not checked."), None);
            }
            return;
        }
        if let Err(reason) = self.check(geometry, entity, location, poses, usage, &class) {
            report.add(
                Severity::Warning,
                code,
                location,
                format!(
                    "{class} {}: {reason}. Spawn collision was not checked for this prop.",
                    location.path
                ),
                None,
            );
        }
    }

    fn check(
        &mut self,
        geometry: &mut Geometry<'_>,
        entity: &Entity,
        location: &Location,
        poses: &[StaticPropPose],
        usage: ModelUse,
        class: &str,
    ) -> Result<(), String> {
        let game = geometry.game;
        let path = static_props::model_path(entity)?;
        if usage == ModelUse::Static {
            self.static_count += 1;
            if self.static_count > bsp::MAX_STATIC_PROPS {
                return Err("Static prop count limit exceeded".into());
            }
            StaticProps::model_record(&path).map_err(|e| e.to_string())?;
            if self.static_paths.len() >= bsp::MAX_STATIC_PROP_MODELS
                && !self.static_paths.contains(&path)
            {
                return Err("Static prop model dictionary limit exceeded".into());
            }
            self.static_paths.insert(path.clone());
        }
        if self.models.len() >= MAX_CHECKED_MODELS && !self.models.contains_key(&path) {
            return Err("Prop model check limit exceeded".into());
        }
        let model = self
            .models
            .entry(path.clone())
            .or_insert_with(|| model(game, &path, &mut self.bytes))
            .as_ref()
            .map_err(Clone::clone)?;
        let header = model.header;
        let (solid, pose, check_followers) = if usage == ModelUse::Static {
            let prop = static_props::authored(entity, header)
                .map_err(|error| format!("{path}: {error}"))?;
            for pose in poses {
                pose.validate_model_bounds(header)?;
            }
            (
                prop.solid,
                static_props::checked_transform(&prop, header)?,
                false,
            )
        } else {
            let override_data = class.ends_with("_override");
            if !override_data {
                let data = model
                    .metadata
                    .as_ref()
                    .map_err(|e| format!("{path}: {e}"))?;
                self.bases
                    .validate(game, usage, data, &mut self.bytes)
                    .map_err(|e| format!("{path}: {e}"))?;
            }
            let Some(prop) = geometry
                .brushes
                .prop_pose(&mut geometry.materials, entity)?
            else {
                return Ok(());
            };
            if prop.check_followers
                && model
                    .metadata
                    .as_ref()
                    .map_err(|e| format!("{path}: {e}"))?
                    .bone_followers
            {
                return Err(format!("{path} uses bone followers"));
            }
            (prop.solid, prop.transform, prop.check_followers)
        };
        let collision = if solid == 6 || check_followers {
            let collision = model
                .collision
                .get_or_init(|| collision(game, &path, model, &mut self.bytes))
                .clone()?;
            if usage != ModelUse::Static && collision.as_ref().is_some_and(|c| c.solids > 1) {
                return Err(format!("{path} has multiple physics solids"));
            }
            collision
        } else {
            None
        };
        let ([min, max], physics) = match solid {
            2 => {
                let bounds = if usage == ModelUse::Static {
                    header.render_bounds()
                } else {
                    [header.hull_mins, header.hull_maxs]
                };
                (bounds.map(|p| DVec3::from_array(p.map(f64::from))), None)
            }
            6 => {
                let collision = collision
                    .ok_or_else(|| format!("{}.phy is missing", &path[..path.len() - 4]))?;
                if collision.hulls.is_empty() {
                    return Ok(());
                }
                (collision.bounds, Some((pose, collision)))
            }
            _ => return Ok(()),
        };
        let center = pose.transform_point3((min + max) * 0.5);
        let half = pose.matrix3.abs() * ((max - min) * 0.5);
        if !(center - half).is_finite()
            || !(center + half).is_finite()
            || (center.abs() + half).max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
        {
            return Err("Prop collision exceeds Source coordinate limits".into());
        }
        geometry.colliders.push(Collider {
            path: format!(
                "{class} {}",
                if location.object == Some(map_core::ObjectId::Entity(entity.id)) {
                    format!("entity:{}", entity.id)
                } else {
                    location.path.clone()
                }
            ),
            mins: center - half,
            maxs: center + half,
            physics,
        });
        Ok(())
    }
}
