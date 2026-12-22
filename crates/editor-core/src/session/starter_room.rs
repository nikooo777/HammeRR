use std::collections::BTreeMap;

use glam::{DVec3, Vec3};
use map_core::{EditError, ObjectId, Plane, edit};
use source_formats::fgd::ClassKind;

use super::{Actor, SelectMode, Session};

const HALF_WIDTH: f64 = 256.0;
const HEIGHT: f64 = 192.0;
const WALL: f64 = 16.0;
const SPAWN_DISTANCE: f64 = 176.0;
const SPAWN_SPACING: f64 = 64.0;
const OUTSIDE_MATERIAL: &str = "tools/toolsnodraw";
const FLOOR_MATERIAL: &str = "de_cbble/woodfloor01";
const WALL_MATERIAL: &str = "cs_italy/plasterwall01";
const CEILING_MATERIAL: &str = "cs_italy/plasterwall02";
const LIGHT: &str = "255 236 200 250";
const TEAM_SPAWNS: [&str; 2] = ["info_player_terrorist", "info_player_counterterrorist"];
const SINGLE_SPAWN: &str = "info_player_start";

struct Slab {
    mins: DVec3,
    maxs: DVec3,
    inward: DVec3,
    material: &'static str,
}

fn slabs() -> [Slab; 6] {
    let outer = HALF_WIDTH + WALL;
    let slab = |mins, maxs, inward, material| Slab {
        mins,
        maxs,
        inward,
        material,
    };
    [
        slab(
            DVec3::new(-outer, -outer, -WALL),
            DVec3::new(outer, outer, 0.0),
            DVec3::Z,
            FLOOR_MATERIAL,
        ),
        slab(
            DVec3::new(-outer, -outer, HEIGHT),
            DVec3::new(outer, outer, HEIGHT + WALL),
            DVec3::NEG_Z,
            CEILING_MATERIAL,
        ),
        slab(
            DVec3::new(-outer, -outer, 0.0),
            DVec3::new(outer, -HALF_WIDTH, HEIGHT),
            DVec3::Y,
            WALL_MATERIAL,
        ),
        slab(
            DVec3::new(-outer, HALF_WIDTH, 0.0),
            DVec3::new(outer, outer, HEIGHT),
            DVec3::NEG_Y,
            WALL_MATERIAL,
        ),
        slab(
            DVec3::new(-outer, -HALF_WIDTH, 0.0),
            DVec3::new(-HALF_WIDTH, HALF_WIDTH, HEIGHT),
            DVec3::X,
            WALL_MATERIAL,
        ),
        slab(
            DVec3::new(HALF_WIDTH, -HALF_WIDTH, 0.0),
            DVec3::new(outer, HALF_WIDTH, HEIGHT),
            DVec3::NEG_X,
            WALL_MATERIAL,
        ),
    ]
}

impl Session {
    pub fn map_is_empty(&self) -> bool {
        let map = self.document.vmf();
        map.world.solids.is_empty() && map.entities.is_empty()
    }

    pub fn create_starter_room(&mut self, actor: Actor) -> Result<Vec<ObjectId>, String> {
        if !self.map_is_empty() {
            return Err("A starter room needs an empty map. Use File > New first.".into());
        }
        let mut entities = vec![(
            self.entity_properties(
                "light",
                ClassKind::Point,
                BTreeMap::from([("_light".into(), LIGHT.into())]),
            )?,
            DVec3::new(0.0, 0.0, HEIGHT - 24.0),
        )];
        let teams = TEAM_SPAWNS
            .iter()
            .all(|classname| self.definitions.class(classname).is_some());
        let spawns = if teams {
            TEAM_SPAWNS.as_slice()
        } else {
            &[SINGLE_SPAWN]
        };
        for (team, classname) in spawns.iter().enumerate() {
            let (x, yaw) = if team == 0 {
                (-SPAWN_DISTANCE, "0 0 0")
            } else {
                (SPAWN_DISTANCE, "0 180 0")
            };
            for y in [-SPAWN_SPACING, SPAWN_SPACING] {
                entities.push((
                    self.entity_properties(
                        classname,
                        ClassKind::Point,
                        BTreeMap::from([("angles".into(), yaw.into())]),
                    )?,
                    DVec3::new(x, y, 1.0),
                ));
            }
        }
        let ids = self.edit(actor, "create starter room", |tx| {
            let mut ids = Vec::new();
            for slab in slabs() {
                let mut solid = edit::block_solid(tx, slab.mins, slab.maxs, OUTSIDE_MATERIAL)?;
                for side in &mut solid.sides {
                    if Plane::from_points(side.plane.0)
                        .is_some_and(|plane| plane.normal.dot(slab.inward) > 0.99)
                    {
                        side.material = slab.material.to_ascii_uppercase();
                    }
                }
                ids.push(tx.add_solid(solid)?);
            }
            for ((classname, properties), origin) in &entities {
                ids.push(edit::create_entity(
                    tx,
                    classname,
                    Some(*origin),
                    properties,
                    Vec::new(),
                )?);
            }
            Ok::<_, EditError>(ids)
        })?;
        self.select(&[], SelectMode::Replace)?;
        let mut camera = render::Camera::looking_at(
            Vec3::new(-232.0, -232.0, 136.0),
            Vec3::new(48.0, 48.0, 40.0),
        );
        camera.fov_y_degrees = self.camera.fov_y_degrees;
        self.try_set_camera(camera)?;
        Ok(ids)
    }
}
