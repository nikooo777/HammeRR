use std::collections::BTreeMap;

use super::instances::Scene;
use compiler::map::BrushCollisionScene;
use compiler::materials::Materials;
use glam::{DAffine3, DVec3};
use map_core::checks::{
    Location, MAX_CHECKED_BRUSH_SIDES as MAX_BRUSH_SIDES, Report, SOURCE_COORDINATE_LIMIT, Severity,
};
use map_core::{BrushGeometry, ObjectId};
use source_formats::bsp::contents;
use source_formats::gamefs::GameFs;
use source_formats::vmf::Solid;

const HULL_MINS: DVec3 = DVec3::new(-16.0, -16.0, 0.0);
const HULL_MAXS: DVec3 = DVec3::new(16.0, 16.0, 72.0);
const CONTACT_TOLERANCE: f64 = 0.01;
const AXIS_TOLERANCE: f64 = 1e-12;
const MAX_BLOCKER_NAMES: usize = 4;
const MAX_BOX_COMPARISONS: usize = 2_000_000;
const MAX_CONVEX_WORK: usize = 32_000_000;
#[path = "spawns/terrain.rs"]
mod terrain;
const SPAWN_CONTENTS: i32 =
    contents::SOLID | contents::WINDOW | contents::GRATE | contents::MOVEABLE | contents::MONSTER;
pub(super) const PLAYER_BLOCKING_CONTENTS: i32 = SPAWN_CONTENTS | contents::PLAYERCLIP;
const TEAMS: [(&str, &str); 2] = [
    ("info_player_terrorist", "Terrorist"),
    ("info_player_counterterrorist", "Counter-Terrorist"),
];

pub(super) const SCOPE: &str = "Checks 32 × 32 × 72 standing hulls at visible, unparented team spawns, including resolved instances. Covers world and detail brushes, solid walls, brushes, conveyors, breakables, doors, buttons, linear movers, rotators, platforms, track switches, physics boxes, LOD-snapped terrain and static, dynamic and physics props. Brushes and dynamic props follow up to 16 uniquely named parents. Player clips affect movement only. Allows 0.01 units of surface contact. Other classes, attachments, runtime paths, parented physics objects, removed triangles, ground support and later motion are outside this check.";

pub(super) struct Geometry<'a> {
    pub game: &'a GameFs,
    pub materials: Materials<'a>,
    pub brushes: BrushCollisionScene<'a>,
    pub colliders: Vec<super::props::Collider>,
}

impl<'a> Geometry<'a> {
    pub fn new(scene: &'a Scene<'_>, game: &'a GameFs) -> Self {
        Self {
            game,
            materials: Materials::for_geometry(game),
            brushes: BrushCollisionScene::new(scene.vmf()),
            colliders: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Blockers {
    names: Vec<String>,
    count: usize,
}

impl Blockers {
    fn add(&mut self, name: impl FnOnce() -> String) {
        self.count += 1;
        if self.names.len() < MAX_BLOCKER_NAMES {
            self.names.push(name());
        }
    }

    fn describe(&self) -> String {
        let mut names = self.names.join(", ");
        let extra = self.count - self.names.len();
        if extra > 0 {
            names.push_str(&format!(" and {extra} more"));
        }
        names
    }
}

struct Spawn {
    location: Location,
    label: &'static str,
    mins: DVec3,
    maxs: DVec3,
    blockers: Blockers,
    clips: Blockers,
}

impl Spawn {
    fn block(&mut self, contents: i32, name: impl FnOnce() -> String) {
        if contents & SPAWN_CONTENTS != 0 {
            self.blockers.add(name);
        } else if contents & contents::PLAYERCLIP != 0 {
            self.clips.add(name);
        }
    }
}

struct Projection {
    axis: DVec3,
    min: f64,
    max: f64,
}

fn ambiguous(id: u32, counts: &BTreeMap<u32, usize>) -> bool {
    id == 0 || counts.get(&id) != Some(&1)
}

pub(super) fn check(scene: &Scene<'_>, geometry: Option<Geometry<'_>>, report: &mut Report) {
    let vmf = scene.vmf();
    let counts = scene.counts;
    let mut spawns = Vec::new();
    let mut visible = [false; TEAMS.len()];
    for entity in vmf.entities.iter().filter(|e| !e.hidden) {
        let Some(team) = TEAMS.iter().position(|(classname, _)| {
            entity
                .classname()
                .is_some_and(|name| name.eq_ignore_ascii_case(classname))
        }) else {
            continue;
        };
        visible[team] = true;
        let mut location = scene.child_entity(entity).unwrap_or_else(|| Location {
            object: Some(ObjectId::Entity(entity.id)),
            position: entity.origin().filter(|point| point.is_finite()),
            path: format!("entity:{}", entity.id),
            ambiguous: ambiguous(entity.id, counts),
            ..Default::default()
        });
        location.property = Some("origin".into());
        let origin = entity.origin().filter(|point| {
            point.is_finite() && point.abs().max_element() <= SOURCE_COORDINATE_LIMIT
        });
        if entity.properties.get_all("origin").count() != 1 || origin.is_none() {
            report.add(
                Severity::Warning,
                "spawn_origin",
                &location,
                format!("{} spawn needs one explicit origin with three finite coordinates within ±{SOURCE_COORDINATE_LIMIT} units. Its standing-hull clearance was not checked.", TEAMS[team].1),
                None,
            );
            continue;
        }
        if entity.properties.get_all("classname").count() != 1
            || !entity.solids.is_empty()
            || !matches!(map_core::fog::fixed_parent_binding(entity), Ok(None))
        {
            report.add(
                Severity::Warning,
                "spawn_clearance_unchecked",
                &location,
                "Spawn clearance requires a point spawn with one classname and no runtime parent. Inspect this entity and test its placement in CS:S.",
                None,
            );
            continue;
        }
        let origin = origin.unwrap().as_vec3().as_dvec3();
        if origin == DVec3::ZERO {
            report.add(Severity::Warning, "spawn_origin", &location,
                format!("CS:S skips the {} spawn at 0 0 0 during normal spawn selection. Move it away from the world origin.", TEAMS[team].1), None);
        }
        spawns.push(Spawn {
            location,
            label: TEAMS[team].1,
            mins: origin + HULL_MINS,
            maxs: origin + HULL_MAXS,
            blockers: Blockers::default(),
            clips: Blockers::default(),
        });
    }
    for (team, (classname, label)) in TEAMS.iter().enumerate() {
        if !visible[team] {
            report.add(
                Severity::Warning,
                "missing_team_spawn",
                &Location::default(),
                format!(
                    "No visible {label} spawn ({classname}). Add a spawn before testing that team."
                ),
                None,
            );
        }
    }
    if !visible.iter().any(|present| *present) {
        return;
    }
    report.add(
        Severity::Info,
        "spawn_clearance_scope",
        &Location::default(),
        SCOPE,
        None,
    );
    if spawns.is_empty() {
        return;
    }
    let colliders = geometry
        .as_ref()
        .map_or(&[][..], |g| g.colliders.as_slice());
    check_boxes(&mut spawns, colliders, report);
    let Some(Geometry {
        game,
        mut materials,
        mut brushes,
        ..
    }) = geometry
    else {
        report.add(
            Severity::Warning,
            "spawn_clearance_unchecked",
            &Location::default(),
            "Game content is unavailable. Brush, terrain and prop collision were not checked.",
            None,
        );
        return;
    };
    if let Err(error) = terrain::check(scene, game, &mut spawns) {
        report.add(
            Severity::Warning,
            "spawn_clearance_unchecked",
            &Location::default(),
            format!("Terrain spawn clearance is incomplete. {error}"),
            None,
        );
    }
    for solid in vmf.world.solids.iter().filter(|s| !s.hidden) {
        inspect_brush(
            solid,
            scene.child_brush(solid).unwrap_or_else(|| Location {
                object: Some(ObjectId::Solid(solid.id)),
                ambiguous: ambiguous(solid.id, counts),
                path: format!("world/solid:{}", solid.id),
                ..Default::default()
            }),
            DAffine3::IDENTITY,
            &mut materials,
            &mut spawns,
            report,
        );
    }
    for entity in vmf
        .entities
        .iter()
        .filter(|e| !e.hidden && e.solids.iter().any(|s| !s.hidden))
    {
        let pose = match brushes.pose(&mut materials, entity) {
            Ok(Some(pose)) => pose,
            Ok(None) => continue,
            Err(error) => {
                let location = scene.child_entity(entity).unwrap_or_else(|| Location {
                    object: Some(ObjectId::Entity(entity.id)),
                    ambiguous: ambiguous(entity.id, counts),
                    path: format!("entity:{}", entity.id),
                    ..Location::default()
                });
                report.add(
                    Severity::Warning,
                    "spawn_clearance_unchecked",
                    &location,
                    format!(
                        "Initial brush collision for {} was not checked: {error}.",
                        location.path
                    ),
                    None,
                );
                continue;
            }
        };
        for solid in entity
            .solids
            .iter()
            .filter(|s| !s.hidden && Some(s.id) != pose.origin_solid)
        {
            inspect_brush(
                solid,
                scene.child_brush(solid).unwrap_or_else(|| Location {
                    object: Some(ObjectId::Entity(entity.id)),
                    ambiguous: ambiguous(entity.id, counts) || ambiguous(solid.id, counts),
                    path: format!("entity:{}/solid:{}", entity.id, solid.id),
                    ..Default::default()
                }),
                pose.transform,
                &mut materials,
                &mut spawns,
                report,
            );
        }
    }
    for spawn in spawns {
        if spawn.blockers.count != 0 {
            report.add(Severity::Warning, "spawn_clearance", &spawn.location,
                format!("{} spawn's 32 × 32 × 72 standing hull intersects {}. Move the spawn or inspect the blocking geometry.", spawn.label, spawn.blockers.describe()), None);
        }
        if spawn.clips.count != 0 {
            report.add(Severity::Warning, "spawn_movement", &spawn.location,
                format!("{} spawn intersects {}. CS:S ignores player clips when choosing spawns. A player can get stuck here.", spawn.label, spawn.clips.describe()), None);
        }
    }
}

fn check_boxes(spawns: &mut [Spawn], colliders: &[super::props::Collider], report: &mut Report) {
    let mut order: Vec<_> = (0..spawns.len()).collect();
    order.sort_unstable_by(|&a, &b| {
        spawns[a]
            .mins
            .x
            .total_cmp(&spawns[b].mins.x)
            .then(a.cmp(&b))
    });
    let mut work = 0;
    let mut consume = |report: &mut Report| {
        work += 1;
        if work > MAX_BOX_COMPARISONS {
            report.add(
                Severity::Warning,
                "spawn_clearance_unchecked",
                &Location::default(),
                "Too many spawn and prop box pairs. Remaining collision pairs were not checked.",
                None,
            );
            return false;
        }
        true
    };
    for (i, &index) in order.iter().enumerate() {
        let a = &spawns[index];
        for &other in &order[i + 1..] {
            let b = &spawns[other];
            if b.mins.x >= a.maxs.x - CONTACT_TOLERANCE {
                break;
            }
            if !consume(report) {
                return;
            }
            if overlaps(a.mins, a.maxs, b.mins, b.maxs) {
                report.add(Severity::Warning, "spawn_overlap", &a.location, format!("{} spawn {} shares standing space with {} spawn {}. Separate their 32 × 32 × 72 hulls.", a.label, a.location.path, b.label, b.location.path), None);
                break;
            }
        }
    }
    let mut remaining = MAX_CONVEX_WORK;
    for prop in colliders {
        let start = order.partition_point(|&i| spawns[i].maxs.x <= prop.mins.x + CONTACT_TOLERANCE);
        for &index in &order[start..] {
            let spawn = &mut spawns[index];
            if spawn.mins.x >= prop.maxs.x - CONTACT_TOLERANCE {
                break;
            }
            if !consume(report) {
                return;
            }
            if !overlaps(prop.mins, prop.maxs, spawn.mins, spawn.maxs) {
                continue;
            }
            let mask = if let Some((pose, collision)) = &prop.physics {
                match intersects_physics(*pose, collision, spawn, &mut remaining) {
                    Some(mask) => mask,
                    None => {
                        report.add(Severity::Warning, "spawn_clearance_unchecked", &spawn.location,
                            format!("The convex collision work limit was reached at {}. Remaining prop intersections were not checked.", prop.path), None);
                        return;
                    }
                }
            } else {
                contents::SOLID
            };
            spawn.block(mask, || prop.path.clone());
        }
    }
}

fn intersects_physics(
    pose: glam::DAffine3,
    collision: &super::props::Collision,
    spawn: &Spawn,
    remaining: &mut usize,
) -> Option<i32> {
    let mut mask = 0;
    for hull in &collision.hulls {
        let count = hull.triangles.len();
        let axes = 3 + 10 * count;
        *remaining = remaining.checked_sub(axes.checked_mul(axes + count * 3)?)?;
        let triangles: Vec<_> = hull
            .triangles
            .iter()
            .map(|triangle| triangle.map(|point| pose.transform_point3(point.as_dvec3())))
            .collect();
        let projections = triangle_projections(&triangles);
        if intersects_box(&projections, spawn.mins, spawn.maxs) {
            mask |= hull.contents;
            if mask & SPAWN_CONTENTS != 0 {
                break;
            }
        }
    }
    Some(mask)
}

fn inspect_brush(
    solid: &Solid,
    mut location: Location,
    transform: DAffine3,
    materials: &mut Materials<'_>,
    spawns: &mut [Spawn],
    report: &mut Report,
) {
    if solid.sides.iter().any(|side| side.displacement.is_some()) {
        return;
    }
    let mut geometry = match checked_geometry(solid) {
        Ok(geometry) => geometry,
        Err(reason) => {
            report.add(
                Severity::Warning,
                "spawn_clearance_unchecked",
                &location,
                format!(
                    "Brush {} was excluded from spawn clearance: {reason}.",
                    location.path
                ),
                None,
            );
            return;
        }
    };
    if transform != DAffine3::IDENTITY {
        geometry.mins = DVec3::MAX;
        geometry.maxs = DVec3::MIN;
        for face in &mut geometry.faces {
            face.plane.normal = transform.transform_vector3(face.plane.normal);
            face.plane.dist += face.plane.normal.dot(transform.translation);
            for point in &mut face.vertices {
                *point = transform.transform_point3(*point);
                geometry.mins = geometry.mins.min(*point);
                geometry.maxs = geometry.maxs.max(*point);
            }
        }
        if !geometry.mins.is_finite()
            || !geometry.maxs.is_finite()
            || geometry.mins.abs().max(geometry.maxs.abs()).max_element() > SOURCE_COORDINATE_LIMIT
        {
            report.add(
                Severity::Warning,
                "spawn_clearance_unchecked",
                &location,
                format!(
                    "The initial position of brush {} exceeds Source coordinate limits.",
                    location.path
                ),
                None,
            );
            return;
        }
    }
    if !spawns
        .iter()
        .any(|spawn| overlaps(geometry.mins, geometry.maxs, spawn.mins, spawn.maxs))
    {
        return;
    }
    location.position = Some(geometry.center());
    let mask = match materials.collision_contents(solid, &geometry) {
        Ok(mask) if mask & PLAYER_BLOCKING_CONTENTS == 0 => return,
        Ok(mask) => mask,
        Err(reason) => {
            report.add(Severity::Warning, "spawn_clearance_unchecked", &location, format!("Brush {} near a spawn was excluded from clearance: {reason}. Its collision is uncertain.", location.path), None);
            return;
        }
    };
    let projections = project_faces(
        geometry
            .faces
            .iter()
            .map(|face| (face.vertices.as_slice(), face.plane.normal)),
    );
    for spawn in spawns {
        if overlaps(geometry.mins, geometry.maxs, spawn.mins, spawn.maxs)
            && intersects_box(&projections, spawn.mins, spawn.maxs)
        {
            spawn.block(mask, || format!("brush {}", location.path));
        }
    }
}

fn checked_geometry(solid: &Solid) -> Result<BrushGeometry, &'static str> {
    if solid.sides.len() > MAX_BRUSH_SIDES {
        return Err("more than 256 sides");
    }
    let geometry = BrushGeometry::from_solid(solid).map_err(|_| "invalid brush geometry")?;
    if !geometry.mins.is_finite()
        || !geometry.maxs.is_finite()
        || geometry.mins.abs().max(geometry.maxs.abs()).max_element() > SOURCE_COORDINATE_LIMIT
        || geometry.faces.iter().any(|face| {
            !face.plane.normal.is_finite()
                || !face.plane.dist.is_finite()
                || face
                    .vertices
                    .iter()
                    .any(|point| !closed_corner(*point, &geometry))
        })
    {
        return Err("brush is not closed, finite and within Source coordinate bounds");
    }
    Ok(geometry)
}

fn closed_corner(point: DVec3, geometry: &BrushGeometry) -> bool {
    if !point.is_finite() {
        return false;
    }
    let normals = geometry
        .faces
        .iter()
        .filter(|face| face.plane.distance_to(point).abs() < map_core::plane::ON_EPSILON * 4.0)
        .map(|face| face.plane.normal)
        .collect::<Vec<_>>();
    for (index, first) in normals.iter().enumerate() {
        for (next, second) in normals.iter().enumerate().skip(index + 1) {
            if normals
                .iter()
                .skip(next + 1)
                .any(|third| first.cross(*second).dot(*third).abs() > 1e-8)
            {
                return true;
            }
        }
    }
    false
}

fn overlaps(mins: DVec3, maxs: DVec3, other_mins: DVec3, other_maxs: DVec3) -> bool {
    mins.cmplt(other_maxs - DVec3::splat(CONTACT_TOLERANCE))
        .all()
        && maxs
            .cmpgt(other_mins + DVec3::splat(CONTACT_TOLERANCE))
            .all()
}

fn add_axis(axes: &mut Vec<DVec3>, axis: DVec3) {
    if axis.length_squared() <= AXIS_TOLERANCE * AXIS_TOLERANCE {
        return;
    }
    let axis = axis.normalize();
    if !axes.iter().any(|other| {
        (*other - axis).abs().max_element() <= AXIS_TOLERANCE
            || (*other + axis).abs().max_element() <= AXIS_TOLERANCE
    }) {
        axes.push(axis);
    }
}

fn triangle_projections(triangles: &[[DVec3; 3]]) -> Vec<Projection> {
    project_faces(triangles.iter().map(|points| {
        let [a, b, c] = *points;
        (points.as_slice(), (b - a).cross(c - a))
    }))
}

fn project_faces<'a>(faces: impl Iterator<Item = (&'a [DVec3], DVec3)> + Clone) -> Vec<Projection> {
    let mut axes = vec![DVec3::X, DVec3::Y, DVec3::Z];
    for (vertices, normal) in faces.clone() {
        add_axis(&mut axes, normal);
        for (index, point) in vertices.iter().enumerate() {
            let edge = vertices[(index + 1) % vertices.len()] - *point;
            for box_axis in [DVec3::X, DVec3::Y, DVec3::Z] {
                add_axis(&mut axes, edge.cross(box_axis));
            }
        }
    }
    axes.into_iter()
        .map(|axis| {
            let (min, max) = faces
                .clone()
                .flat_map(|(vertices, _)| vertices)
                .map(|point| point.dot(axis))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), value| {
                    (lo.min(value), hi.max(value))
                });
            Projection { axis, min, max }
        })
        .collect()
}

fn intersects_box(projections: &[Projection], mins: DVec3, maxs: DVec3) -> bool {
    let center = (mins + maxs) * 0.5;
    let half_size = (maxs - mins) * 0.5;
    projections.iter().all(|projection| {
        let middle = center.dot(projection.axis);
        let radius = half_size.dot(projection.axis.abs());
        projection.max > middle - radius + CONTACT_TOLERANCE
            && projection.min < middle + radius - CONTACT_TOLERANCE
    })
}
