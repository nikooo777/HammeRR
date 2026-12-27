use std::cell::OnceCell;
use std::collections::BTreeMap;

use glam::{DAffine3, DMat3, DVec3, Vec3};
use map_core::BrushGeometry;
use map_core::brush::{is_door, is_linear_mover};
use map_core::fog::{self, ParentContext};
use map_core::query::source_angle_basis;
use source_formats::entity_resources::ModelUse;
use source_formats::vmf::{Entity, Vmf};

use super::origins::{OriginPlan, SavedOrigins, native_position, prepare_brush_model_origins};
use super::within_compile_bounds;
use crate::brush_model_pose::{
    authored_angles, initial_offset, pose_key, require_unparented, single_field as field,
};
use crate::materials::Materials;
use crate::{Control, Report};

mod motion;

pub(crate) use motion::{SpawnFrame, resets_angles, spawn_frame, spawn_parent_class};

pub struct BrushCollisionPose {
    pub transform: DAffine3,
    pub origin_solid: Option<u32>,
}

impl BrushCollisionPose {
    pub const WORLD: Self = Self {
        transform: DAffine3::IDENTITY,
        origin_solid: None,
    };
}

fn integer(fields: &[(String, String)], name: &str) -> Result<i32, String> {
    field(fields, name)?.map_or(Ok(0), |raw| {
        raw.trim()
            .parse()
            .map_err(|_| format!("{name} must be an integer"))
    })
}

fn number(fields: &[(String, String)], name: &str) -> Result<f32, String> {
    field(fields, name)?.map_or(Ok(0.0), |raw| {
        raw.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{name} must be finite"))
    })
}

pub(crate) fn collision_number(entity: &Entity, name: &str) -> Result<f32, String> {
    number(&entity.properties.0, name)
}

fn parent_name(entity: &Entity) -> Result<Option<&str>, String> {
    for connection in entity.connections.iter().flatten() {
        let output = pose_key(&connection.output)?;
        if matches!(
            output.to_ascii_lowercase().as_str(),
            "classname"
                | "origin"
                | "angles"
                | "angle"
                | "targetname"
                | "parentname"
                | "parentattachment"
                | "spawnflags"
                | "spawnpos"
                | "movedir"
                | "lip"
                | "distance"
                | "height"
                | "rotation"
                | "modelscale"
                | "solid"
                | "notsolid"
                | "solidity"
                | "solidbsp"
                | "startdisabled"
                | "collisiongroup"
        ) {
            return Err(format!(
                "Collision field {output} cannot be supplied by a connection"
            ));
        }
    }
    fog::fixed_parent_binding(entity)
}

pub struct RuntimePropPose {
    pub solid: u8,
    pub transform: DAffine3,
    pub check_followers: bool,
}

pub fn initial_prop_collision_pose(entity: &Entity) -> Result<Option<RuntimePropPose>, String> {
    prop_pose(entity, || {
        require_unparented(&entity.properties.0)?;
        parent_name(entity)?;
        Ok(None)
    })
}

fn point_frame(
    entity: &Entity,
    class: &str,
    parent: Option<SpawnFrame>,
) -> Result<SpawnFrame, String> {
    if !entity.solids.is_empty() {
        return Err(format!("{class} requires a point entity"));
    }
    let fields = &entity.properties.0;
    let angles = crate::brush_model_pose::point_frame_angles(class, fields)?;
    spawn_frame(
        class,
        fields,
        native_position(initial_offset(fields)?)?,
        angles,
        parent,
        || Err("Point entities have no brush bounds".into()),
    )
}

fn prop_pose(
    entity: &Entity,
    parent: impl FnOnce() -> Result<Option<Parent>, String>,
) -> Result<Option<RuntimePropPose>, String> {
    let fields = &entity.properties.0;
    let class = field(fields, "classname")?
        .ok_or("Missing classname")?
        .to_ascii_lowercase();
    let flags = integer(fields, "spawnflags")?;
    let (solid, check_followers) = match ModelUse::prop(&class) {
        Some(ModelUse::Physics) => {
            if class == "prop_physics_multiplayer" {
                return Err(
                    "Multiplayer physics mode depends on model data and server settings".into(),
                );
            }
            if flags & 0x200000 != 0 {
                return Err("Physics with disabled simulation collisions is unsupported".into());
            }
            (6, false)
        }
        Some(ModelUse::Dynamic) => {
            let solid = match integer(fields, "solid")? {
                0 => return Ok(None),
                2 => 2,
                6 => 6,
                _ => return Err("Dynamic prop solid must be 0, 2 or 6".into()),
            };
            if flags & 256 != 0 {
                return Ok(None);
            }
            (solid, integer(fields, "DisableBoneFollowers")? == 0)
        }
        _ => return Err("Expected a dynamic or physics prop".into()),
    };
    if integer(fields, "CollisionGroup")? != 0 {
        return Err("Custom collision groups are unsupported".into());
    }
    let parent = parent()?;
    if solid == 2 && parent.is_some_and(|p| p.rotated_bsp) {
        return Err("Bounding box collision aligned to a rotated BSP root is unsupported".into());
    }
    let frame = point_frame(entity, &class, parent.map(|p| p.frame))?;
    let transform = if solid == 2 {
        DAffine3::from_translation(frame.initial.translation)
    } else {
        frame.initial
    };
    Ok(Some(RuntimePropPose {
        solid,
        transform,
        check_followers,
    }))
}

pub(crate) fn slide_projection([low, high]: [DVec3; 2], angles: Vec3) -> (Vec3, f32) {
    let direction = source_angle_basis(angles.as_dvec3()).x_axis.as_vec3();
    // CS:S expands the BSP model by one unit on each side before the door subtracts two.
    let size = (high.as_vec3() + 1.0) - (low.as_vec3() - 1.0) - 2.0;
    (direction, (direction * size).abs().element_sum())
}

fn model_bounds(
    materials: &mut Materials<'_>,
    entity: &Entity,
    plan: &OriginPlan,
    pivot: DVec3,
) -> Result<[DVec3; 2], String> {
    let mut low = DVec3::MAX;
    let mut high = DVec3::MIN;
    for solid in entity
        .solids
        .iter()
        .filter(|s| !s.hidden && !plan.volumes.contains(&s.id))
    {
        let geometry = BrushGeometry::from_solid(solid)
            .map_err(|e| format!("Mover solid {}: {e}", solid.id))?;
        if materials.collision_contents(solid, &geometry)? == 0 {
            continue;
        }
        low = low.min(geometry.mins - pivot);
        high = high.max(geometry.maxs - pivot);
    }
    if !within_compile_bounds(low) || !within_compile_bounds(high) {
        return Err("Mover needs compiled brush bounds within the map limits".into());
    }
    Ok([low, high])
}

fn origin_plan(materials: &mut Materials<'_>, entity: &Entity) -> Result<OriginPlan, String> {
    let mut report = Report::default();
    let plan = prepare_brush_model_origins(materials, entity, &mut report, &Control::default())?;
    if let Some(error) = report
        .diagnostics
        .into_iter()
        .find(|item| item.level == crate::Level::Error)
    {
        return Err(error.message);
    }
    if !entity
        .solids
        .iter()
        .any(|solid| !solid.hidden && !plan.volumes.contains(&solid.id))
    {
        return Err("Brush model needs visible geometry besides its origin brush".into());
    }
    Ok(plan)
}

fn solid_brush(class: &str, fields: &[(String, String)]) -> Result<bool, String> {
    let flags = || integer(fields, "spawnflags");
    let solid = match class {
        "func_brush" | "func_reflective_glass" => match integer(fields, "Solidity")? {
            0 => integer(fields, "StartDisabled")? == 0,
            1 => false,
            2 => true,
            _ => return Err("Solidity must be 0, 1 or 2".into()),
        },
        "func_wall_toggle" => flags()? & 1 == 0,
        "func_conveyor" => flags()? & 2 == 0,
        name if is_door(name) || is_linear_mover(name) => flags()? & 8 == 0,
        "func_rotating" => flags()? & 64 == 0,
        "func_rot_button" | "momentary_rot_button" => flags()? & 1 == 0,
        "func_lod" => integer(fields, "Solid")? == 0,
        "func_physbox" | "func_physbox_multiplayer" => integer(fields, "notsolid")? == 0,
        "func_wall"
        | "func_breakable"
        | "func_breakable_surf"
        | "func_button"
        | "func_plat"
        | "func_platrot"
        | "func_trackchange"
        | "func_trackautochange" => true,
        "func_train" | "func_tracktrain" | "func_tanktrain" if flags()? & 8 != 0 => false,
        "func_train" | "func_tracktrain" | "func_tanktrain" | "func_guntarget" => {
            return Err(format!("{class} placement depends on its runtime path"));
        }
        _ => false,
    };
    if solid && integer(fields, "CollisionGroup")? != 0 {
        return Err("Custom collision groups are unsupported".into());
    }
    Ok(solid)
}

#[derive(Clone, Copy)]
struct Parent {
    frame: SpawnFrame,
    depth: usize,
    rotated_bsp: bool,
}

fn rotated_bsp_root(entity: &Entity, frame: SpawnFrame) -> Result<bool, String> {
    if frame.initial.matrix3 == DMat3::IDENTITY || entity.solids.is_empty() {
        return Ok(false);
    }
    let fields = &entity.properties.0;
    let class = field(fields, "classname")?
        .ok_or("Missing parent classname")?
        .to_ascii_lowercase();
    Ok(match class.as_str() {
        "func_brush"
        | "func_reflective_glass"
        | "func_rotating"
        | "func_door_rotating"
        | "momentary_rot_button" => integer(fields, "solidbsp")? != 0,
        "func_door" | "func_rot_button" | "func_physbox" | "func_physbox_multiplayer" => false,
        name => !is_linear_mover(name),
    })
}

#[derive(Clone, Copy)]
struct Binding<'a> {
    entity: &'a Entity,
    next: Option<&'a str>,
}

fn kept_between_rounds(class: &str) -> bool {
    matches!(
        class.to_ascii_lowercase().as_str(),
        "func_brush"
            | "func_wall"
            | "func_buyzone"
            | "func_illusionary"
            | "func_hostage_rescue"
            | "func_bomb_target"
            | "info_target"
            | "trigger_soundscape"
    )
}

pub fn round_parent_warnings(vmf: &Vmf, mut warn: impl FnMut(&Entity, String)) {
    let parents = OnceCell::new();
    let mut remaining = fog::MAX_NAME_MATCH_BYTES;
    for entity in vmf
        .entities
        .iter()
        .filter(|e| !e.hidden && e.classname().is_some_and(kept_between_rounds))
    {
        let Ok(Some(name)) = fog::fixed_parent_binding(entity) else {
            continue;
        };
        let parent = parents
            .get_or_init(|| ParentContext::new(vmf))
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|parents| parents.named_entity_bounded(name, "parentname", &mut remaining));
        match parent {
            Ok(parent) => {
                if let Some(class) = parent.classname()
                    && spawn_parent_class(class).is_some()
                    && !kept_between_rounds(class)
                {
                    warn(
                        entity,
                        format!(
                            "CS:S can remove this child when it recreates its {class} parent {name:?} at round start. Use a child that also respawns or remove the parent link."
                        ),
                    );
                }
            }
            Err(error) => warn(
                entity,
                format!("Cannot check the parent across rounds: {error}"),
            ),
        }
    }
}

pub struct BrushCollisionScene<'a> {
    vmf: &'a Vmf,
    parents: OnceCell<Result<ParentContext<'a>, String>>,
    saved_origins: OnceCell<Result<SavedOrigins, String>>,
    names: BTreeMap<String, Result<Binding<'a>, String>>,
    frames: BTreeMap<u32, Result<Parent, String>>,
    remaining: usize,
    geometry_work: usize,
}

impl<'a> BrushCollisionScene<'a> {
    pub fn new(vmf: &'a Vmf) -> Self {
        Self {
            vmf,
            parents: OnceCell::new(),
            saved_origins: OnceCell::new(),
            names: BTreeMap::new(),
            frames: BTreeMap::new(),
            remaining: fog::MAX_NAME_MATCH_BYTES,
            geometry_work: crate::instances::MAX_GEOMETRY_WORK,
        }
    }

    fn named(&mut self, name: &str) -> Result<Binding<'a>, String> {
        let context = self
            .parents
            .get_or_init(|| ParentContext::new(self.vmf))
            .as_ref()
            .map_err(Clone::clone)?;
        self.names
            .entry(name.to_owned())
            .or_insert_with(|| {
                let entity =
                    context.named_entity_bounded(name, "parentname", &mut self.remaining)?;
                Ok(Binding {
                    entity,
                    next: parent_name(entity)?,
                })
            })
            .clone()
    }

    fn brush_frame(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
        class: &str,
        parent: Option<SpawnFrame>,
    ) -> Result<(SpawnFrame, Option<u32>), String> {
        for solid in entity.solids.iter().filter(|s| !s.hidden) {
            if solid.sides.len() > map_core::checks::MAX_CHECKED_BRUSH_SIDES
                || solid.sides.iter().any(|s| s.displacement.is_some())
            {
                return Err(format!(
                    "Cannot calculate brush model pose for solid {}",
                    solid.id
                ));
            }
            self.geometry_work = self
                .geometry_work
                .checked_sub(solid.sides.len().pow(3))
                .ok_or("Brush pose geometry work limit exceeded")?;
        }
        let mut plan = origin_plan(materials, entity)?;
        self.saved_origins
            .get_or_init(|| SavedOrigins::read(self.vmf))
            .as_ref()
            .map_err(Clone::clone)?
            .apply(entity, &mut plan)?;
        let pivot = plan.position.unwrap_or(DVec3::ZERO);
        let fields = &entity.properties.0;
        let frame = spawn_frame(
            class,
            fields,
            pivot,
            authored_angles(fields)?,
            parent,
            || model_bounds(materials, entity, &plan, pivot),
        )?;
        Ok((frame, plan.volumes.first().copied()))
    }

    fn parent_frame(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
        parent: Option<SpawnFrame>,
    ) -> Result<SpawnFrame, String> {
        let fields = &entity.properties.0;
        field(fields, "targetname")?;
        let class = field(fields, "classname")?.ok_or("Missing parent classname")?;
        match spawn_parent_class(class) {
            Some(true) => self
                .brush_frame(materials, entity, class, parent)
                .map(|(frame, _)| frame),
            Some(false) => point_frame(entity, class, parent),
            None => Err(format!("Unsupported parent class {class}")),
        }
    }

    fn parent(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
    ) -> Result<Option<Parent>, String> {
        let mut chain: Vec<&Entity> = Vec::new();
        let mut binding = parent_name(entity)?;
        let mut parent = None;
        while let Some(name) = binding {
            if chain.len() == fog::MAX_PARENT_DEPTH {
                return Err(format!(
                    "Fixed parent chain exceeds {} parents",
                    fog::MAX_PARENT_DEPTH
                ));
            }
            let Binding {
                entity: target,
                next,
            } = self
                .named(name)
                .map_err(|error| format!("Parent {name:?}: {error}"))?;
            if target.id == entity.id || chain.iter().any(|ancestor| ancestor.id == target.id) {
                return Err(format!("Fixed parent chain contains a cycle at {name:?}"));
            }
            if let Some(frame) = self.frames.get(&target.id) {
                let cached = frame.clone()?;
                if chain.len() + cached.depth > fog::MAX_PARENT_DEPTH {
                    return Err(format!(
                        "Fixed parent chain exceeds {} parents",
                        fog::MAX_PARENT_DEPTH
                    ));
                }
                parent = Some(cached);
                break;
            }
            chain.push(target);
            binding = next;
        }
        for target in chain.into_iter().rev() {
            let frame = self
                .parent_frame(materials, target, parent.map(|p| p.frame))
                .and_then(|frame| {
                    let rotated_bsp = match parent {
                        Some(parent) => parent.rotated_bsp,
                        None => rotated_bsp_root(target, frame)?,
                    };
                    Ok(Parent {
                        frame,
                        depth: parent.map_or(1, |p| p.depth + 1),
                        rotated_bsp,
                    })
                })
                .map_err(|error| format!("Parent entity {}: {error}", target.id));
            self.frames.insert(target.id, frame.clone());
            parent = Some(frame?);
        }
        Ok(parent)
    }

    pub fn prop_pose(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
    ) -> Result<Option<RuntimePropPose>, String> {
        prop_pose(entity, || self.parent(materials, entity))
    }

    pub(crate) fn brush_model_frame(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
        class: &str,
    ) -> Result<(SpawnFrame, Option<u32>), String> {
        let parent = self.parent(materials, entity)?.map(|p| p.frame);
        self.brush_frame(materials, entity, class, parent)
    }

    pub fn pose(
        &mut self,
        materials: &mut Materials<'_>,
        entity: &Entity,
    ) -> Result<Option<BrushCollisionPose>, String> {
        let fields = &entity.properties.0;
        let class = field(fields, "classname")?
            .ok_or("Missing classname")?
            .to_ascii_lowercase();
        if class == map_core::brush::DETAIL_CLASS {
            return Ok(Some(BrushCollisionPose::WORLD));
        }
        if !solid_brush(&class, fields)? {
            return Ok(None);
        }
        let (frame, origin_solid) = self.brush_model_frame(materials, entity, &class)?;
        let mut transform = frame.initial;
        transform.translation -= transform.matrix3 * frame.authored.translation;
        Ok(Some(BrushCollisionPose {
            transform,
            origin_solid,
        }))
    }
}
