use std::collections::BTreeMap;

use compiler::static_props;
use glam::DVec3;
use map_core::checks::{Location, Report, Severity};
use source_formats::bsp::{self, StaticProps};
use source_formats::gamefs::GameFs;
use source_formats::mdl::{self, ModelHeader};
use source_formats::vmf::Entity;

const READ_BUDGET: usize = 256 * 1024 * 1024;

pub(super) struct BoxCollider {
    pub id: u32,
    pub path: String,
    pub mins: DVec3,
    pub maxs: DVec3,
}

#[derive(Default)]
pub(super) struct Checks {
    models: BTreeMap<String, Result<ModelHeader, String>>,
    physics: BTreeMap<String, Result<(), String>>,
    bytes: usize,
    count: usize,
    pub boxes: Vec<BoxCollider>,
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

fn model(game: &GameFs, path: &str, bytes: &mut usize) -> Result<ModelHeader, String> {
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
    Ok(header)
}

impl Checks {
    pub(super) fn inspect(
        &mut self,
        game: &GameFs,
        entity: &Entity,
        location: &Location,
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
        if let Err(reason) = self.check(game, entity, location) {
            report.add(
                Severity::Warning,
                "static_prop_unchecked",
                location,
                format!(
                    "Static prop {}: {reason}. Spawn collision was not checked for this prop.",
                    entity.id
                ),
                None,
            );
        }
    }

    fn check(&mut self, game: &GameFs, entity: &Entity, location: &Location) -> Result<(), String> {
        let path = static_props::model_path(entity)?;
        if self.models.len() >= bsp::MAX_STATIC_PROP_MODELS && !self.models.contains_key(&path) {
            return Err("static-prop model dictionary limit exceeded".into());
        }
        let header = self
            .models
            .entry(path.clone())
            .or_insert_with(|| model(game, &path, &mut self.bytes))
            .clone()?;
        let prop = static_props::authored(entity, header)?;
        let pose = static_props::checked_transform(&prop, header)?;
        match prop.solid {
            2 => {
                let [min, max] = header
                    .render_bounds()
                    .map(|p| DVec3::from_array(p.map(f64::from)));
                let center = pose.transform_point3((min + max) * 0.5);
                let half = pose.matrix3.abs() * ((max - min) * 0.5);
                self.boxes.push(BoxCollider {
                    id: entity.id,
                    path: location.path.clone(),
                    mins: center - half,
                    maxs: center + half,
                });
            }
            6 => {
                self.physics
                    .entry(path.clone())
                    .or_insert_with(|| {
                        let phy = format!("{}.phy", &path[..path.len() - 4]);
                        let data = read(game, &phy, bsp::MAX_PHYSICS_BYTES, &mut self.bytes)?;
                        mdl::validate_physics(&data, header.checksum)
                            .map(|_| ())
                            .map_err(|e| format!("{phy}: {e}"))
                    })
                    .clone()?;
            }
            _ => {}
        }
        Ok(())
    }
}
