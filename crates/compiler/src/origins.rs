use std::collections::BTreeSet;

use map_core::instance_order::OriginCustody;
use source_formats::bsp::surf;
use source_formats::vmf::{Entity, Solid};

use super::*;

pub(crate) struct OriginPlan {
    pub position: Option<DVec3>,
    pub volumes: BTreeSet<u32>,
}

pub(super) struct SavedOrigins(HashMap<u32, OriginCustody>);

impl SavedOrigins {
    pub(super) fn read(vmf: &Vmf) -> Result<Self, String> {
        Ok(Self(
            map_core::instance_order::read(vmf)?
                .into_iter()
                .flat_map(|ordering| ordering.origin_custody)
                .map(|custody| (custody.entity, custody))
                .collect(),
        ))
    }

    pub(super) fn apply(&self, entity: &Entity, plan: &mut OriginPlan) -> Result<(), String> {
        if let Some(custody) = self.0.get(&entity.id) {
            let pivot = crate::instances::validate_origin_custody(entity, plan, custody)
                .map_err(|error| format!("Brush model entity {}: {error}", entity.id))?;
            plan.position = Some(native_position(pivot)?);
        }
        Ok(())
    }
}

pub(crate) fn native_position(point: DVec3) -> Result<DVec3, String> {
    if !within_compile_bounds(point) {
        return Err(format!(
            "Brush-model origin requires finite coordinates within ±{MAX_COMPILE_COORD} units"
        ));
    }
    let native = point.as_vec3().as_dvec3();
    if !within_compile_bounds(native) {
        return Err("Brush-model origin cannot be represented by finite native coordinates".into());
    }
    Ok(native)
}

pub(crate) fn checked_geometry(solid: &Solid, report: &mut Report) -> Option<BrushGeometry> {
    let object = format!("solid:{}", solid.id);
    if solid.sides.iter().any(|side| {
        side.plane.0.iter().any(|point| !point.is_finite())
            || Plane::from_points(side.plane.0).is_some_and(|plane| {
                !plane.normal.is_finite()
                    || !plane.dist.is_finite()
                    || plane.dist < -MAX_COMPILE_COORD * plane.normal.abs().element_sum()
            })
    }) {
        report.diagnostics.push(bounds_error(object));
        return None;
    }
    let geometry = match BrushGeometry::from_solid(solid) {
        Ok(geometry) => geometry,
        Err(error) => {
            report.diagnostics.push(Diagnostic::error(
                format!("invalid brush: {error}"),
                Some(object),
                None,
            ));
            return None;
        }
    };
    if !within_compile_bounds(geometry.mins) || !within_compile_bounds(geometry.maxs) {
        report.diagnostics.push(bounds_error(object));
        return None;
    }
    if geometry.faces.len() != solid.sides.len() {
        for (index, side) in solid.sides.iter().enumerate() {
            if side.displacement.is_some()
                && let Err(error) = map_core::displacement::native::effective_face(&geometry, index)
            {
                report.diagnostics.push(Diagnostic::error(
                    format!("side:{}: {error}", side.id),
                    Some(object),
                    Some(geometry.center()),
                ));
                return None;
            }
        }
    }
    Some(geometry)
}

pub(crate) fn origin_material(
    materials: &mut crate::materials::Materials<'_>,
    solid: &Solid,
    control: &Control,
) -> Result<bool, String> {
    let mut origin = false;
    let mut grate = false;
    for side in &solid.sides {
        control.checkpoint()?;
        let material = materials.load(&side.material)?;
        let contents = materials.get(material).contents;
        origin |= contents & contents::ORIGIN != 0;
        grate |= contents & contents::GRATE != 0;
    }
    if origin && grate {
        return Err(format!(
            "Solid {} mixes GRATE and ORIGIN materials; use separate brushes",
            solid.id
        ));
    }
    Ok(origin)
}

pub(crate) fn prepare_origins(
    materials: &mut crate::materials::Materials<'_>,
    entity: &Entity,
    report: &mut Report,
    control: &Control,
) -> Result<OriginPlan, String> {
    let mut plan = OriginPlan {
        position: entity.origin(),
        volumes: BTreeSet::new(),
    };
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        if !origin_material(materials, solid, control)
            .map_err(|error| format!("Origin brush solid {}: {error}", solid.id))?
        {
            continue;
        }
        plan.volumes.insert(solid.id);
        if plan.volumes.len() > 1 {
            report.diagnostics.push(Diagnostic::error(
                "Use one visible origin brush per runtime brush entity",
                Some(format!("solid:{}", solid.id)),
                entity.origin(),
            ));
        }
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            report.diagnostics.push(Diagnostic::error(
                "Origin brushes cannot contain displacements",
                Some(format!("solid:{}", solid.id)),
                None,
            ));
            continue;
        }
        if let Some(geometry) = checked_geometry(solid, report)
            && plan.volumes.len() == 1
        {
            plan.position = Some(geometry.center());
        }
    }
    Ok(plan)
}

pub fn nodraw_brush_model_origin(game: &GameFs, entity: &Entity) -> Result<DVec3, String> {
    Ok(nodraw_brush_model(game, entity)?.origin)
}

pub struct NodrawBrushModel {
    pub origin: DVec3,
    pub local_bounds: [DVec3; 2],
}

pub fn nodraw_brush_model(game: &GameFs, entity: &Entity) -> Result<NodrawBrushModel, String> {
    if entity.solids.len() > map_core::subobject::MAX_SOLIDS {
        return Err("Nodraw brush model exceeds the preview brush limit".into());
    }
    let solids = entity.solids.iter().filter(|solid| !solid.hidden);
    if solids.clone().any(|solid| {
        !(4..=map_core::subobject::MAX_SIDES).contains(&solid.sides.len())
            || solid.sides.iter().any(|side| side.displacement.is_some())
    }) {
        return Err("Nodraw brush model needs bounded brush solids without displacements".into());
    }
    let control = Control::default();
    let mut materials = Materials::for_geometry(game);
    let mut report = Report::default();
    let plan = prepare_brush_model_origins(&mut materials, entity, &mut report, &control)?;
    let mut carriers = 0;
    let mut mins = DVec3::MAX;
    let mut maxs = DVec3::MIN;
    for solid in solids {
        let origin_volume = plan.volumes.contains(&solid.id);
        for side in &solid.sides {
            let material = materials.load(&side.material)?;
            let material = materials.get(material);
            let expected = if origin_volume {
                contents::ORIGIN
            } else {
                contents::SOLID
            };
            if !material.found
                || material.draws
                || material.contents != expected
                || material.surface & surf::NODRAW == 0
                || material.surface & (surf::SKY | surf::SKY2D) != 0
                || !material.unsupported_flags.is_empty()
            {
                return Err(
                    "Use nodraw faces on the carrier and origin faces on its origin brush".into(),
                );
            }
        }
        if !origin_volume {
            if let Some(geometry) = checked_geometry(solid, &mut report)
                && let Some(origin) = plan.position
            {
                let low = geometry.mins - origin;
                let high = geometry.maxs - origin;
                if !within_compile_bounds(low) || !within_compile_bounds(high) {
                    return Err(
                        "Nodraw brush model local geometry exceeds Source map coordinates".into(),
                    );
                }
                mins = mins.min(low);
                maxs = maxs.max(high);
            }
            carriers += 1;
        }
    }
    if let Some(error) = report
        .diagnostics
        .iter()
        .find(|item| item.level == crate::Level::Error)
    {
        return Err(error.message.clone());
    }
    if carriers == 0 {
        return Err(
            "Nodraw brush model needs a carrier brush in addition to any origin brush".into(),
        );
    }
    Ok(NodrawBrushModel {
        origin: plan
            .position
            .ok_or("Nodraw brush model needs an explicit origin or one origin brush")?,
        local_bounds: [mins, maxs],
    })
}

pub(super) fn prepare_brush_model_origins(
    materials: &mut Materials<'_>,
    entity: &Entity,
    report: &mut Report,
    control: &Control,
) -> Result<OriginPlan, String> {
    let brush_model = entity.solids.iter().any(|solid| !solid.hidden);
    if brush_model {
        if entity
            .properties
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("origin") && key != "origin")
        {
            return Err("Brush-model origin requires canonical property origin".into());
        }
        crate::brush_model_pose::initial_offset(&entity.properties.0)?;
        for connection in entity.connections.iter().flatten() {
            if crate::brush_model_pose::pose_key(&connection.output)?.eq_ignore_ascii_case("origin")
            {
                return Err(
                    "Brush-model origin cannot be supplied through a connection output".into(),
                );
            }
        }
    }
    let mut plan = prepare_origins(materials, entity, report, control)?;
    if brush_model {
        plan.position = plan.position.map(native_position).transpose()?;
    }
    Ok(plan)
}

impl Map<'_> {
    pub(super) fn origin_material(
        &mut self,
        solid: &Solid,
        control: &Control,
    ) -> Result<bool, String> {
        origin_material(&mut self.materials, solid, control)
    }
    pub(super) fn prepare_origins(
        &mut self,
        entity: &Entity,
        report: &mut Report,
        control: &Control,
    ) -> Result<OriginPlan, String> {
        prepare_brush_model_origins(&mut self.materials, entity, report, control)
    }
}
