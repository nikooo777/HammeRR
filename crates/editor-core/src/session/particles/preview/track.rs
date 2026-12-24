use std::str::FromStr;

use glam::{DVec3, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use map_core::fog::ParentContext;
use map_core::{Document, ObjectId, connections, linked_path};
use render::particle_preview::TrackMotion;
use source_formats::gamefs::GameFs;
use source_formats::vmf::{Connection, Entity};

use super::{Evaluation, require_rest_pose, unique_property};

const NO_USER_CONTROL: u32 = 2;
const PASSABLE: u32 = 8;
const FIXED_ORIENTATION: u32 = 16;
const REQUIRED_FLAGS: u32 = NO_USER_CONTROL | PASSABLE | FIXED_ORIENTATION;

fn number<T: FromStr>(entity: &Entity, key: &str, default: T) -> Result<T, String> {
    unique_property(entity, key)?.map_or(Ok(default), |value| {
        value.trim().parse().map_err(|_| {
            format!(
                "Train or path entity {} needs a numeric {key} field",
                entity.id
            )
        })
    })
}

fn origin(entity: &Entity) -> Result<Vec3, String> {
    entity
        .origin()
        .filter(|point| point.is_finite() && point.abs().max_element() <= SOURCE_COORDINATE_LIMIT)
        .map(|point| point.as_vec3())
        .ok_or_else(|| {
            format!(
                "Path node {} needs an origin within Source map coordinates",
                entity.id
            )
        })
}

fn straight_segment(points: &[Vec3]) -> Result<(Vec3, Vec3), String> {
    let [start, interior @ .., end] = points else {
        return Err("Tracktrain preview needs at least two linked path_track nodes".into());
    };
    let origin = start.as_dvec3();
    let direction = end.as_dvec3() - origin;
    let terminal = direction.length_squared();
    let mut previous = 0.0;
    for point in interior {
        let offset = point.as_dvec3() - origin;
        let distance = offset.dot(direction);
        if offset.cross(direction) != DVec3::ZERO || distance <= previous || distance >= terminal {
            return Err(
                "Tracktrain path nodes must follow one straight line in travel order".into(),
            );
        }
        previous = distance;
    }
    Ok((*start, *end))
}

pub(super) fn resolve(
    document: &Document,
    context: &ParentContext<'_>,
    evaluation: &Evaluation,
    game: &GameFs,
    entity: &Entity,
    tool_textures: bool,
) -> Result<TrackMotion, String> {
    if tool_textures {
        return Err("Turn off Tool textures to preview a nodraw train parent".into());
    }
    for key in ["classname", "targetname", "parentname", "parentattachment"] {
        unique_property(entity, key)?;
    }
    require_rest_pose(entity)?;
    let speed = number(entity, "speed", 0.0_f32)?;
    if !speed.is_finite() || speed <= 0.0 || f64::from(speed) > linked_path::MAX_TRAIN_SPEED {
        return Err(format!(
            "Train Initial Speed must be positive and at most {} units/s",
            linked_path::MAX_TRAIN_SPEED
        ));
    }

    if entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("func_train"))
    {
        let helper = corner_startup(document, evaluation, entity)?;
        let points = path_points(
            document,
            context,
            evaluation,
            entity,
            "path_corner",
            Some(helper),
        )?;
        return corner_motion(game, entity, &points, speed);
    }
    let points = path_points(document, context, evaluation, entity, "path_track", None)?;
    straight_train(game, entity, points, speed)
}

fn path_points(
    document: &Document,
    context: &ParentContext<'_>,
    evaluation: &Evaluation,
    train: &Entity,
    path_class: &str,
    startup_helper: Option<u32>,
) -> Result<Vec<Vec3>, String> {
    let first_name =
        unique_property(train, "target")?.ok_or("Set the train's First Stop Target")?;
    let first = context.named_entity(first_name, "First Stop Target")?;
    let graph = linked_path::inspect(document, first.id).map_err(|error| error.to_string())?;
    if graph.classname != path_class || graph.closed || graph.nodes.first() != Some(&first.id) {
        return Err(format!(
            "Train First Stop Target must start an open {path_class} chain"
        ));
    }
    if let Some(helper) = startup_helper {
        validate_corner_inputs(document, &graph.nodes, train, helper)?;
    }
    graph
        .nodes
        .iter()
        .map(|&id| {
            let node = document
                .entity(id)
                .ok_or("Train path node is unavailable")?;
            let name =
                unique_property(node, "targetname")?.ok_or("Train path node needs a name")?;
            if context.named_entity(name, "Path Node Name")?.id != id {
                return Err("Train path node name resolves to a different entity".into());
            }
            for key in [
                "classname",
                "target",
                "origin",
                "parentname",
                "parentattachment",
                "altpath",
            ] {
                unique_property(node, key)?;
            }
            if !evaluation.objects.contains(&ObjectId::Entity(node.id))
                || number(node, "spawnflags", 0_u32)? != 0
                || number(node, "speed", 0.0_f32)? != 0.0
            {
                return Err(
                    "Train path nodes must be visible with zero flags and no speed changes".into(),
                );
            }
            if path_class == "path_corner" && number(node, "wait", 0.0_f32)? != 0.0 {
                return Err("Corner train paths need zero waits".into());
            }
            origin(node)
        })
        .collect()
}

fn validate_corner_inputs(
    document: &Document,
    nodes: &[u32],
    train: &Entity,
    helper: u32,
) -> Result<(), String> {
    const WORK_LIMIT: &str = "Corner train input validation exceeds its work limit";
    let mut remaining = linked_path::MAX_REFERENCE_WORK
        .checked_sub(document.vmf().entities.len())
        .ok_or(WORK_LIMIT)?;
    let targets = nodes
        .iter()
        .copied()
        .chain([train.id])
        .map(|id| {
            let entity = document
                .entity(id)
                .ok_or("Corner train path target is unavailable")?;
            let name = unique_property(entity, "targetname")?
                .ok_or("Corner train path targets must have names")?;
            Ok::<_, String>((id, name))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for source in document
        .vmf()
        .entities
        .iter()
        .filter(|entity| !entity.hidden)
    {
        let protected = source.id == train.id || nodes.contains(&source.id);
        remaining = remaining
            .checked_sub(source.properties.0.len())
            .ok_or(WORK_LIMIT)?;
        let raw = source.properties.iter().filter_map(|(key, value)| {
            key.get(..2)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on"))
                .then_some((value, true))
        });
        let structured = source
            .connections
            .iter()
            .flatten()
            .map(|connection| (connection.value.as_str(), false));
        for (value, raw) in structured.chain(raw) {
            if protected {
                return Err("Corner train and path nodes cannot have outputs".into());
            }
            remaining = remaining.checked_sub(value.len() + 1).ok_or(WORK_LIMIT)?;
            let target = Connection::fields_in(value)
                .next()
                .ok_or("Missing I/O target")?;
            for &(id, name) in &targets {
                if source.id == helper && id == train.id && !raw {
                    continue;
                }
                if connections::bounded_event_name_matches(name, target, &mut remaining)? {
                    return Err("Corner train and path nodes cannot have other incoming I/O".into());
                }
            }
        }
    }
    Ok(())
}

fn straight_train(
    game: &GameFs,
    entity: &Entity,
    mut points: Vec<Vec3>,
    speed: f32,
) -> Result<TrackMotion, String> {
    if number(entity, "spawnflags", 0_u32)? != REQUIRED_FLAGS {
        return Err("Tracktrain parents require No User Control, Passable and Fixed Orientation with the other flags off".into());
    }
    if number(entity, "velocitytype", 0_u32)? != 0
        || number(entity, "ManualSpeedChanges", 0_u32)? != 0
    {
        return Err(
            "Tracktrain parents require instantaneous velocity and Manual Train Speed off".into(),
        );
    }
    let maximum = number(entity, "startspeed", 0.0_f32)?;
    if !maximum.is_finite() || maximum != 0.0 && maximum < speed {
        return Err("Tracktrain Initial Speed must be within Max Speed".into());
    }
    straight_segment(&points)?;
    let height = number(entity, "height", 0.0_f32)?;
    if !height.is_finite() {
        return Err("Tracktrain Height above track must be finite".into());
    }
    let lift = Vec3::new(0.0, 0.0, height);
    for point in &mut points {
        *point += lift;
        if !point.is_finite() || point.as_dvec3().abs().max_element() > SOURCE_COORDINATE_LIMIT {
            return Err(
                "Tracktrain path leaves Source map coordinates at its authored height".into(),
            );
        }
    }
    let (start, end) = straight_segment(&points)?;
    let pivot = compiler::map::nodraw_brush_model_origin(game, entity)?.as_vec3();
    if pivot != start {
        return Err(
            "Tracktrain pivot must match the first path_track origin plus Height above track"
                .into(),
        );
    }
    TrackMotion::straight(pivot, end - start, speed)
}

fn corner_startup(
    document: &Document,
    evaluation: &Evaluation,
    entity: &Entity,
) -> Result<u32, String> {
    if number(entity, "spawnflags", 0_u32)? != PASSABLE
        || ["parentname", "parentattachment"].iter().any(|key| {
            entity
                .properties
                .get_all(key)
                .any(|value| !value.is_empty())
        })
    {
        return Err("Corner train needs Passable only and no parent".into());
    }
    let startup = linked_path::startup_helpers(document, &[], entity.id)
        .map_err(|error| error.to_string())?;
    let [helper] = startup.as_slice() else {
        return Err("Set up the corner train with Start moving in Linked paths".into());
    };
    if !evaluation.objects.contains(&ObjectId::Entity(*helper)) {
        return Err("Show the corner train's map-start helper in the working view".into());
    }
    Ok(*helper)
}

fn corner_motion(
    game: &GameFs,
    entity: &Entity,
    points: &[Vec3],
    speed: f32,
) -> Result<TrackMotion, String> {
    let model = compiler::map::nodraw_brush_model(game, entity)?;
    let [mins, maxs] = model.local_bounds.map(|point| point.as_vec3());
    let pivot = model.origin.as_vec3();
    if mins + maxs != Vec3::ZERO || points.first() != Some(&pivot) {
        return Err(
            "Corner train needs a centered nodraw hull with its pivot at the first corner".into(),
        );
    }
    TrackMotion::corners(pivot, points, speed)
}
