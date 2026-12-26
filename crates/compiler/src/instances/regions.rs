use map_core::compile_region::{self, Scope};

use super::*;
use crate::cordons::{self, EntitySelection};
use crate::map::origins;
use crate::materials::Materials;

struct Filter<'a, 'fs> {
    scope: Scope,
    materials: Option<&'a mut Materials<'fs>>,
    control: &'a Control,
    collapse: bool,
    report: Report,
    deferred: bool,
    keep: cordons::Selection,
}

impl Filter<'_, '_> {
    fn brush(&mut self, solid: &Solid) -> Result<bool, String> {
        let Some(brush) =
            cordons::intersecting_brush(solid, &self.scope, &mut self.report, self.control)?
        else {
            return Ok(false);
        };
        if brush.terrain_cut.is_some() {
            return Err(format!(
                "Child compile region cuts terrain on solid:{}. Include the complete base and displaced grid or cut the terrain in the parent map",
                solid.id
            ));
        }
        if !self.scope.covers(brush.geometry.mins, brush.geometry.maxs) {
            self.check_liquid(solid)?;
        }
        self.keep.solids.insert(solid.id);
        Ok(true)
    }

    fn check_liquid(&mut self, solid: &Solid) -> Result<(), String> {
        let Some(materials) = self.materials.as_deref_mut() else {
            if self.collapse {
                return Err(format!(
                    "Collapse needs mounted materials to check the child compile-region boundary on solid:{}",
                    solid.id
                ));
            }
            self.deferred = true;
            return Ok(());
        };
        for side in &solid.sides {
            self.control.checkpoint()?;
            let index = materials.load(&side.material)?;
            if materials.get(index).contents & crate::water::LIQUID_CONTENTS != 0 {
                return Err(format!(
                    "Child compile region cuts a liquid on solid:{}. Include the complete liquid or cut it in the parent map",
                    solid.id
                ));
            }
        }
        Ok(())
    }

    fn model(&mut self, entity: &Entity, ordering: &ordering::ScopePlan) -> Result<bool, String> {
        let solids = entity.solids.iter().filter(|solid| !solid.hidden);
        if let Some(kind) = crate::water_analog::declared(entity) {
            let pivot = brush_models::origin(entity)?;
            let mut cuts = cordons::liquid::Cuts::default();
            for solid in solids {
                self.control.checkpoint()?;
                cuts.prepare_analog(entity, kind, solid, pivot, &self.scope, &mut self.report)?;
                if !cuts.is_empty() {
                    return Err(format!(
                        "Child compile region cuts stationary water on solid:{}. Include the complete volume or cut it in the parent map",
                        solid.id
                    ));
                }
            }
            return Ok(self.scope.contains(pivot));
        }
        let custody = ordering.origin_custody(entity.id);
        if let Some(materials) = self.materials.as_deref_mut() {
            let before = self.report.diagnostics.len();
            let plan = origins::prepare_origins(materials, entity, &mut self.report, self.control)?;
            if let Some(error) = self.report.diagnostics[before..]
                .iter()
                .find(|d| d.level == crate::Level::Error)
            {
                return Err(error.message.clone());
            }
            let pivot = match custody {
                Some(custody) => validate_origin_custody(entity, &plan, custody)?,
                None => plan.position.unwrap_or(DVec3::ZERO),
            };
            return Ok(self.scope.contains(pivot));
        }
        let include = self.scope.contains(entity.origin().unwrap_or(DVec3::ZERO));
        if custody.is_none() && solids.clone().count() > 1 {
            for solid in solids {
                self.control.checkpoint()?;
                let geometry = origins::checked_geometry(solid, &mut self.report)
                    .ok_or("Child compile region cannot determine a possible brush pivot")?;
                if self.scope.contains(geometry.center()) != include {
                    return Err("The child compile region depends on a possible origin brush. Load contents or compile with mounted materials to resolve the pivot".into());
                }
            }
        }
        Ok(include)
    }

    fn entity(&mut self, entity: &Entity, ordering: &ordering::ScopePlan) -> Result<bool, String> {
        self.control.checkpoint()?;
        if declarations::is_declaration(entity) {
            return Ok(true);
        }
        match cordons::select_entity(entity, &self.scope, &mut self.report, self.control)? {
            EntitySelection::Whole(include) => Ok(include),
            EntitySelection::ByBrush => {
                let mut include = false;
                for solid in &entity.solids {
                    include |= self.brush(solid)?;
                }
                Ok(include)
            }
            EntitySelection::ByPivot => self.model(entity, ordering),
        }
    }
}

pub(super) fn filter(
    child: &mut Vmf,
    ordering: &mut ordering::ScopePlan,
    materials: Option<&mut Materials<'_>>,
    purpose: PreparationPurpose<'_>,
    work: &mut usize,
    control: &Control,
) -> Result<Option<(String, usize)>, String> {
    let Some(scope) = compile_region::active(child).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    if has_too_many_ids(child) {
        return Err("Child compile region exceeds the source object or side limit".into());
    }
    if purpose.materials().is_some() && materials.is_none() {
        return Err("Child compile region requires the mounted material resolver".into());
    }
    if purpose.is_collapse() {
        compile_region::saved(child).map_err(|error| error.to_string())?;
        if child.entities.iter().any(|entity| entity.hidden)
            || child.solids().any(|solid| solid.hidden)
        {
            return Err(
                "Show or remove hidden child objects before collapsing a child compile region"
                    .into(),
            );
        }
    }
    for solid in bindings::visible_solids(child) {
        control.checkpoint()?;
        if solid.sides.len() > MAX_BRUSH_SIDES {
            return Err(format!(
                "Child compile region exceeds {MAX_BRUSH_SIDES} sides on solid:{}",
                solid.id
            ));
        }
        *work = work
            .checked_add(solid.sides.len().pow(3))
            .filter(|work| *work <= MAX_GEOMETRY_WORK)
            .ok_or("Child compile region exceeds the shared geometry-work limit")?;
    }
    let mut selected = Filter {
        scope,
        materials,
        control,
        collapse: purpose.is_collapse(),
        report: Report::default(),
        deferred: false,
        keep: cordons::Selection::default(),
    };
    for solid in &child.world.solids {
        selected
            .brush(solid)
            .map_err(|error| format!("Child solid {}: {error}", solid.id))?;
    }
    for entity in child.entities.iter().filter(|entity| !entity.hidden) {
        if selected
            .entity(entity, ordering)
            .map_err(|error| format!("Child entity {}: {error}", entity.id))?
        {
            selected.keep.entities.insert(entity.id);
        }
    }
    control.checkpoint()?;
    let before = child.entities.len() + child.solids().count();
    ordering
        .name_slots
        .retain(|(id, saved)| saved.is_some() || selected.keep.entities.contains(id));
    selected.keep.retain(child);
    child.cordon = None;
    child
        .extra
        .retain(|node| !node.key.eq_ignore_ascii_case("cordons"));
    let omitted = before - child.entities.len() - child.solids().count();
    let mut message = String::from(
        "Applied the child compile region before placement. Only a parent region adds a seal.",
    );
    if omitted != 0 {
        let noun = if omitted == 1 { "object" } else { "objects" };
        message.push_str(&format!(" Excluded {omitted} hidden or out-of-region {noun}. References to omitted targets may be unresolved."));
    }
    if selected.deferred {
        message.push_str(" Load contents or compile with mounted materials to check crossing brushes for liquids.");
    }
    if let Some(warning) = selected.report.diagnostics.first() {
        message.push(' ');
        message.push_str(&warning.message);
    }
    Ok(Some((message, omitted)))
}
