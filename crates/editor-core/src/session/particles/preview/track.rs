use std::str::FromStr;

use glam::{DVec3, Vec3};
use map_core::checks::SOURCE_COORDINATE_LIMIT;
use map_core::fog::ParentContext;
use map_core::{Document, ObjectId, linked_path};
use render::particle_preview::TrackMotion;
use source_formats::gamefs::GameFs;
use source_formats::vmf::Entity;

use super::{Evaluation, require_rest_pose, unique_property};

const NO_USER_CONTROL: u32 = 2;
const PASSABLE: u32 = 8;
const FIXED_ORIENTATION: u32 = 16;
const REQUIRED_FLAGS: u32 = NO_USER_CONTROL | PASSABLE | FIXED_ORIENTATION;

fn number<T: FromStr>(entity: &Entity, key: &str, default: T) -> Result<T, String> {
    unique_property(entity, key)?.map_or(Ok(default), |value| {
        value.trim().parse().map_err(|_| {
            format!(
                "Tracktrain entity {} needs a numeric {key} field",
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
                "Path track {} needs an origin within Source map coordinates",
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
        return Err("Turn off Tool textures to preview a nodraw tracktrain parent".into());
    }
    for key in ["classname", "targetname", "parentname", "parentattachment"] {
        unique_property(entity, key)?;
    }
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
    require_rest_pose(entity)?;
    let speed = number(entity, "speed", 0.0_f32)?;
    let maximum = number(entity, "startspeed", 0.0_f32)?;
    if !speed.is_finite()
        || speed <= 0.0
        || f64::from(speed) > linked_path::MAX_TRAIN_SPEED
        || !maximum.is_finite()
        || maximum != 0.0 && maximum < speed
    {
        return Err(format!(
            "Tracktrain Initial Speed must be positive, within Max Speed and at most {} units/s",
            linked_path::MAX_TRAIN_SPEED
        ));
    }
    let first_name =
        unique_property(entity, "target")?.ok_or("Set the tracktrain’s First Stop Target")?;
    let first = context.named_entity(first_name, "First Stop Target")?;
    let graph = linked_path::inspect(document, first.id).map_err(|error| error.to_string())?;
    if graph.classname != "path_track" || graph.closed || graph.nodes.first() != Some(&first.id) {
        return Err("Tracktrain First Stop Target must start an open path_track chain".into());
    }
    let mut points = Vec::with_capacity(graph.nodes.len());
    for id in graph.nodes {
        let node = document
            .entity(id)
            .ok_or("Tracktrain path node is unavailable")?;
        let name =
            unique_property(node, "targetname")?.ok_or("Tracktrain path node needs a name")?;
        if context.named_entity(name, "Path Track Name")?.id != id {
            return Err("Tracktrain path node name resolves to a different entity".into());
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
                "Tracktrain path nodes must be visible with zero flags and no speed changes".into(),
            );
        }
        points.push(origin(node)?);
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
    let displacement = end - start;
    let duration = displacement.length() / speed;
    if !duration.is_finite() || duration <= 0.0 {
        return Err("Tracktrain path needs a finite positive travel duration".into());
    }
    Ok(TrackMotion {
        pivot,
        displacement,
        duration,
    })
}
