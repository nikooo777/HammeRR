use std::collections::{BTreeMap, BTreeSet};

use glam::DVec3;
use map_core::{
    BrushGeometry, Document, EditError, Plane,
    compile_region::{self, Bounds, Scope},
};
use source_formats::{
    bsp::{contents, surf},
    vmf::{Entity, Solid},
};

use crate::{
    Control, Diagnostic, Report,
    emit::stored_vertex,
    map::{Map, origins},
    materials::Materials,
    water::{self, LIQUID_CONTENTS},
    water_analog,
    winding::{ON_EPSILON, Winding},
};

const CAP_MATERIAL: &str = "tools/toolsnodraw";
const MAX_CLIP_WORK: usize = 16_000_000;

pub(super) fn check_analog(
    entity: &Entity,
    solid: &Solid,
    pivot: DVec3,
    scope: &Scope,
    report: &mut Report,
) -> Result<(), String> {
    let reject = |reason: &str| {
        format!(
            "Compile region {} (entity:{}, solid:{}): {reason}",
            water_analog::WATER_ANALOG_CLASSNAME,
            entity.id,
            solid.id
        )
    };
    if solid.sides.len() > super::MAX_SIDES_PER_BRUSH {
        return Err(reject("too many sides to check the water volume"));
    }
    let geometry = origins::checked_geometry(solid, report)
        .ok_or_else(|| reject("cannot determine the complete water volume"))?;
    let origin = origins::native_position(pivot)?;
    let (mins, maxs) =
        water_analog::stationary_bounds(origin, geometry.mins - origin, geometry.maxs - origin)
            .map_err(|error| reject(&error))?;
    let mins = mins.min(geometry.mins);
    let maxs = maxs.max(geometry.maxs);
    if scope.covers(mins, maxs) {
        if !scope.contains(pivot) {
            report.diagnostics.push(Diagnostic::warning(
                "The stationary water volume is inside the region but its pivot is outside. Include the pivot to build this volume.",
                Some(format!("entity:{}", entity.id)),
                Some(geometry.center()),
            ).with_world_position());
        }
        return Ok(());
    }
    if !scope.contains(pivot) && !scope.intersects(mins, maxs) {
        return Ok(());
    }
    let message = reject(
        "include the whole stationary water volume and its pivot or move the region clear of both",
    );
    report.diagnostics.push(Diagnostic::error(
        message.clone(),
        Some(format!("entity:{}", entity.id)),
        Some(geometry.center()),
    ));
    Err(message)
}

#[derive(Default)]
pub(crate) struct Cuts<'a> {
    brushes: BTreeMap<u32, Cut<'a>>,
    pub(super) removed: BTreeSet<u32>,
    discarded: BTreeMap<u32, Vec<Vec<DVec3>>>,
    work: usize,
}

struct Cut<'a> {
    source: &'a Solid,
    top: u32,
    flags: i32,
    expected: BrushGeometry,
}

fn has_headroom(scope: &Scope, bounds: Bounds) -> bool {
    let surface = bounds.maxs.z;
    let Some(ceiling) = scope
        .boxes()
        .iter()
        .map(|region| region.maxs.z)
        .filter(|&z| z - surface > ON_EPSILON)
        .min_by(f64::total_cmp)
    else {
        return false;
    };
    scope.covers(
        DVec3::new(bounds.mins.x, bounds.mins.y, surface),
        DVec3::new(bounds.maxs.x, bounds.maxs.y, ceiling),
    )
}

fn unsupported(id: u32, reason: &str) -> String {
    format!(
        "Compile region liquid cut (solid:{id}): {reason}. Include the complete liquid or disable the region"
    )
}

fn matches_winding(winding: &Winding, vertices: &[DVec3]) -> bool {
    if winding.is_tiny() || winding.0.len() != vertices.len() {
        return false;
    }
    let first = stored_vertex(vertices[0]);
    let Some(start) = winding
        .0
        .iter()
        .position(|&point| stored_vertex(point) == first)
    else {
        return false;
    };
    winding
        .0
        .iter()
        .cycle()
        .skip(start)
        .zip(vertices)
        .all(|(&point, &vertex)| stored_vertex(point) == stored_vertex(vertex))
}

impl<'a> Cuts<'a> {
    pub(super) fn is_empty(&self) -> bool {
        self.brushes.is_empty()
    }

    pub(super) fn prepare(
        &mut self,
        solid: &'a Solid,
        world: Option<(&Scope, &BrushGeometry)>,
        materials: &mut Materials<'_>,
        control: &Control,
    ) -> Result<(), String> {
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            return Ok(());
        }
        let mut flags = 0;
        let mut unsupported_side = None;
        for side in &solid.sides {
            control.checkpoint()?;
            let index = materials.load(&side.material)?;
            let info = materials.get(index);
            flags |= info.contents;
            if !info.found || info.hint || info.skip || !info.unsupported_flags.is_empty() {
                unsupported_side = Some(side.id);
            }
        }
        if flags & LIQUID_CONTENTS == 0 {
            return Ok(());
        }
        let Some((scope, geometry)) = world.filter(|_| flags & contents::DETAIL == 0) else {
            return Err(format!(
                "Compile regions support liquids only in structural world brushes; detail/model liquids require a full-map build (solid:{})",
                solid.id
            ));
        };
        if scope.covers(geometry.mins, geometry.maxs) {
            return Ok(());
        }
        let reject = |reason: &str| unsupported(solid.id, reason);
        if let Some(side) = unsupported_side {
            return Err(reject(&format!(
                "side:{side} needs a mounted material with supported compile flags"
            )));
        }
        if flags & LIQUID_CONTENTS == LIQUID_CONTENTS
            || flags & !(LIQUID_CONTENTS | contents::SOLID | contents::TRANSLUCENT) != 0
        {
            return Err(reject("use one liquid without other special contents"));
        }
        if geometry.faces.len() != solid.sides.len() || solid.sides.iter().any(|side| side.id == 0)
        {
            return Err(reject(
                "each source side needs a distinct active plane and a positive ID",
            ));
        }
        let bounds = scope
            .rectangular_intersection(geometry.mins, geometry.maxs)
            .ok_or_else(|| {
                reject("the selected regions must intersect the liquid bounds in one rectangular volume")
            })?;
        let surface = geometry.maxs.z;
        let top = geometry
            .faces
            .iter()
            .find(|face| face.plane.normal == DVec3::Z && face.plane.dist == surface);
        let Some(top) = top.filter(|_| {
            bounds.maxs.z == surface
                && surface - bounds.mins.z > ON_EPSILON
                && has_headroom(scope, bounds)
                && stored_vertex(geometry.maxs).z == surface
        }) else {
            return Err(reject(
                "keep the original horizontal surface at an exact native height above the floor and below the ceiling",
            ));
        };
        let mut constraints = geometry
            .faces
            .iter()
            .map(|face| face.plane)
            .collect::<Vec<_>>();
        constraints.extend(bounds.planes().into_iter().filter(|plane| {
            plane.distance_to(geometry.mins) > 0.0 || plane.distance_to(geometry.maxs) > 0.0
        }));
        self.work = self.work.saturating_add(constraints.len().pow(3));
        if self.work > MAX_CLIP_WORK {
            return Err(reject("liquid cuts exceed the region geometry work limit"));
        }
        let expected = BrushGeometry::from_planes_strict(&constraints)
            .map_err(|_| reject("the intersection must retain a positive liquid volume"))?;
        if !expected.faces.iter().any(|face| face.side == top.side)
            || (expected.maxs - expected.mins).min_element() <= ON_EPSILON
            || !scope.covers(
                expected.mins.min(stored_vertex(expected.mins)),
                expected.maxs.max(stored_vertex(expected.maxs)),
            )
        {
            return Err(reject(
                "the cut must retain the original surface and a positive liquid volume",
            ));
        }
        let caps = expected
            .faces
            .iter()
            .filter(|face| face.side >= solid.sides.len());
        if caps.clone().next().is_none() {
            return Err(reject("no boundary plane crosses the brush unambiguously"));
        }
        for face in caps {
            if stored_vertex(DVec3::splat(face.plane.dist)).x != face.plane.dist {
                return Err(reject(
                    "a cut coordinate does not survive native vertex storage exactly",
                ));
            }
            if geometry
                .faces
                .iter()
                .flat_map(|side| &side.vertices)
                .any(|&point| {
                    let distance = face.plane.distance_to(point).abs();
                    distance != 0.0 && distance <= ON_EPSILON
                })
            {
                return Err(reject(
                    "the boundary nearly coincides with a source vertex; align it exactly or leave more clearance",
                ));
            }
        }
        for face in &geometry.faces {
            let side = solid.sides[face.side].id;
            if !expected
                .faces
                .iter()
                .any(|retained| retained.side == face.side)
            {
                self.removed.insert(side);
            }
            let points = face
                .vertices
                .iter()
                .copied()
                .map(stored_vertex)
                .collect::<Vec<_>>();
            for plane in &constraints[geometry.faces.len()..] {
                if points.iter().any(|&point| plane.distance_to(point) > 0.0) {
                    let outside = Plane {
                        normal: -plane.normal,
                        dist: -plane.dist,
                    };
                    self.discarded
                        .entry(side)
                        .or_default()
                        .push(outside.clip_behind_exact(&points));
                }
            }
        }
        self.brushes.insert(
            solid.id,
            Cut {
                source: solid,
                top: solid.sides[top.side].id,
                flags,
                expected,
            },
        );
        Ok(())
    }

    pub(super) fn apply(
        &self,
        document: &mut Document,
        materials: &mut Materials<'_>,
        control: &Control,
    ) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        let index = materials.load(CAP_MATERIAL)?;
        let cap = materials.get(index);
        if !cap.found
            || cap.draws
            || cap.contents != contents::SOLID
            || cap.surface != (surf::NODRAW | surf::NOLIGHT)
            || !cap.unsupported_flags.is_empty()
        {
            return Err(format!(
                "Compile region liquid cuts require a mounted {CAP_MATERIAL} with ordinary solid nodraw semantics"
            ));
        }
        let lookups = document
            .vmf()
            .object_ids()
            .count()
            .saturating_mul(self.brushes.len());
        if self.work.saturating_add(lookups) > MAX_CLIP_WORK {
            return Err("Compile region liquid cuts exceed the brush lookup budget. Include more complete volumes or disable the region".into());
        }
        document
            .edit("compile region liquids", |tx| {
                for cut in self.brushes.values() {
                    control.checkpoint().map_err(EditError::Invalid)?;
                    let id = cut.source.id;
                    let caps = cut
                        .expected
                        .faces
                        .iter()
                        .filter(|face| face.side >= cut.source.sides.len())
                        .map(|face| face.plane);
                    compile_region::trim_world_brush(tx, id, caps, CAP_MATERIAL)
                        .map_err(|error| EditError::Invalid(unsupported(id, &error.to_string())))?;
                }
                Ok(())
            })
            .map_err(|error| error.to_string())
    }

    pub(crate) fn validate(
        mut self,
        map: &Map,
        report: &mut Report,
        control: &Control,
    ) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        map.overlays.check_liquid_cuts(&self.discarded, control)?;
        for brush in &map.brushes {
            control.checkpoint()?;
            let Some(cut) = self.brushes.remove(&brush.id) else {
                continue;
            };
            let reject = |reason| unsupported(brush.id, reason);
            if water::horizontal_surface(map, brush).and_then(|side| side.source_id)
                != Some(cut.top)
            {
                return Err(reject(
                    "the original visible horizontal liquid face did not survive",
                ));
            }
            let sides = brush.sides.iter().filter(|side| !side.bevel);
            if sides.clone().count() != cut.expected.faces.len() {
                return Err(reject("the cut lost or merged a source or boundary plane"));
            }
            let mut flags = 0;
            for (side, face) in sides.zip(&cut.expected.faces) {
                let material = map.materials.get(side.material);
                flags |= material.contents;
                let plane = map.planes.get(side.plane);
                let authored = cut.source.sides.get(face.side);
                if plane.normal != face.plane.normal
                    || plane.dist != face.plane.dist
                    || authored.is_some_and(|original| Some(original.id) != side.source_id)
                    || (authored.is_none()
                        && (side.visible || material.surface & surf::NODRAW == 0))
                {
                    return Err(reject(
                        "a compiled plane or face differs from the exact intersection; move the boundary away from nearby planes",
                    ));
                }
                if !side
                    .winding
                    .as_ref()
                    .is_some_and(|winding| matches_winding(winding, &face.vertices))
                {
                    return Err(reject(
                        "a cut face is too small or ambiguous at native precision",
                    ));
                }
            }
            if flags & !contents::SOLID != cut.flags & !contents::SOLID
                || (flags & contents::TRANSLUCENT != 0 && flags != cut.flags)
            {
                return Err(reject("a nodraw cap would change the brush contents"));
            }
            report.diagnostics.push(Diagnostic::info(
                format!("Compile region trimmed the liquid and retained its horizontal surface (side:{})", cut.top),
                Some(format!("solid:{}", brush.id)),
                Some(cut.expected.center()),
            ));
        }
        if let Some((&id, _)) = self.brushes.first_key_value() {
            return Err(unsupported(id, "the clipped brush did not compile"));
        }
        Ok(())
    }
}
