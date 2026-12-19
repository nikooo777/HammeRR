use super::*;
use compiler::map::Map;
use map_core::displacement::native;

const MAX_WORK: usize = 1_000_000;

pub(super) fn check(vmf: &Vmf, game: &GameFs, spawns: &mut [Spawn]) -> Result<(), String> {
    let mut faces = 0;
    for (solid, _) in native::visible_terrain_sources(vmf).filter(|(_, sewn)| *sewn) {
        if solid.sides.len() > MAX_BRUSH_SIDES {
            return Err(format!(
                "Terrain brush {} exceeds {MAX_BRUSH_SIDES} sides.",
                solid.id
            ));
        }
        faces += solid
            .sides
            .iter()
            .filter(|side| side.displacement.is_some())
            .count();
    }
    if faces == 0 {
        return Ok(());
    }
    if let Some(entity) = vmf.entities.iter().find(|entity| {
        !entity.hidden
            && entity.classname() == Some("func_detail")
            && entity.properties.get_all("classname").count() != 1
            && entity.solids.iter().any(|solid| {
                !solid.hidden && solid.sides.iter().any(|side| side.displacement.is_some())
            })
    }) {
        return Err(format!(
            "Terrain entity {} has ambiguous classnames.",
            entity.id
        ));
    }
    let mut report = compiler::Report::default();
    let prepared = Map::prepare_terrain_collision_controlled(
        vmf,
        game,
        &mut report,
        &compiler::Control::default(),
    )
    .map_err(|error| report.preparation_error("Terrain collision", error))?;
    if prepared.map.terrains.len() != faces {
        return Err(format!(
            "The compiler produced {} of {faces} terrain faces.",
            prepared.map.terrains.len()
        ));
    }
    let mut remaining = MAX_WORK;
    let mut consume = |amount| {
        remaining = remaining
            .checked_sub(amount)
            .ok_or("Terrain spawn clearance exceeded its work limit.")?;
        Ok::<_, String>(())
    };
    for terrain in &prepared.map.terrains {
        if terrain.info.min_tessellation & 4 != 0
            || terrain.info.contents & PLAYER_BLOCKING_CONTENTS == 0
        {
            continue;
        }
        let material = prepared.map.materials.get(terrain.material);
        if !material.unsupported_flags.is_empty() {
            return Err(format!(
                "Terrain face {} has unsupported compile flags: {}.",
                terrain.side,
                material.unsupported_flags.join(", ")
            ));
        }
        let positions = terrain.stored_points()?;
        if positions
            .iter()
            .any(|point| !point.is_finite() || point.abs().max_element() > SOURCE_COORDINATE_LIMIT)
        {
            return Err(format!(
                "Terrain face {} has positions outside the Source bounds.",
                terrain.side
            ));
        }
        let mins = positions
            .iter()
            .copied()
            .fold(DVec3::splat(f64::INFINITY), DVec3::min);
        let maxs = positions
            .iter()
            .copied()
            .fold(DVec3::splat(f64::NEG_INFINITY), DVec3::max);
        let mut candidates = Vec::new();
        for (index, spawn) in spawns.iter().enumerate() {
            consume(1)?;
            if overlaps(mins, maxs, spawn.mins, spawn.maxs) {
                candidates.push(index);
            }
        }
        if candidates.is_empty() {
            continue;
        }
        let triangles = terrain
            .info
            .collision_triangle_indices()
            .map_err(|error| error.to_string())?;
        consume(triangles.len())?;
        if triangles.iter().any(|&indices| {
            let [a, b, c] = indices.map(|index| positions[index]);
            (b - a).cross(c - a).length_squared() < AXIS_TOLERANCE
        }) {
            return Err(format!(
                "Terrain face {} has collapsed collision triangles.",
                terrain.side
            ));
        }
        let mut blocked = vec![false; spawns.len()];
        for indices in triangles {
            let points = indices.map(|index| positions[index]);
            let low = points
                .into_iter()
                .fold(DVec3::splat(f64::INFINITY), DVec3::min);
            let high = points
                .into_iter()
                .fold(DVec3::splat(f64::NEG_INFINITY), DVec3::max);
            let mut projections = None;
            for &index in &candidates {
                if blocked[index] {
                    continue;
                }
                consume(1)?;
                let spawn = &spawns[index];
                if !overlaps(low, high, spawn.mins, spawn.maxs) {
                    continue;
                }
                let projections = projections.get_or_insert_with(|| triangle_projections(points));
                consume(projections.len())?;
                if intersects_box(projections, spawn.mins, spawn.maxs) {
                    blocked[index] = true;
                }
            }
        }
        for &index in &candidates {
            if !blocked[index] {
                continue;
            }
            spawns[index]
                .block(|| format!("terrain face {} on brush {}", terrain.side, terrain.solid));
        }
    }
    Ok(())
}

fn triangle_projections(points: [DVec3; 3]) -> Vec<Projection> {
    let mut axes = vec![DVec3::X, DVec3::Y, DVec3::Z];
    add_axis(
        &mut axes,
        (points[1] - points[0]).cross(points[2] - points[0]),
    );
    for index in 0..3 {
        let edge = points[(index + 1) % 3] - points[index];
        for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
            add_axis(&mut axes, edge.cross(axis));
        }
    }
    axes.into_iter()
        .map(|axis| {
            let (min, max) = points
                .into_iter()
                .map(|point| point.dot(axis))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
                    (low.min(v), high.max(v))
                });
            Projection { axis, min, max }
        })
        .collect()
}
