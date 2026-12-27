use glam::DMat3;
use map_core::brush::is_linear_mover;
use map_core::instance_parameters::runtime_brush_class;
use map_core::query::source_angle_basis;
use source_formats::bsp::{contents, surf};
use source_formats::gamefs::GameFs;
use source_formats::vmf::format_vec3;

use super::*;
use crate::asset_sources::BuildMaterialSources;
use crate::brush_model_pose::{self, Pose};
use crate::materials::{MaterialInfo, Materials, Requirements};
use crate::water_analog::{self, WaterBox};

pub(crate) struct Shape {
    pub brushes: usize,
    pub sides: usize,
    pub geometry_work: usize,
}

pub fn is_model(entity: &Entity) -> bool {
    classname(entity).is_some()
}

const PORTALS: [&str; 2] = ["func_areaportal", "func_areaportalwindow"];

pub fn material_owners() -> impl Iterator<Item = &'static str> {
    [
        "worldspawn",
        map_core::brush::DETAIL_CLASS,
        occluders::CLASS,
        visclusters::CLASS,
    ]
    .into_iter()
    .chain(PORTALS)
    .chain(WaterBox::KINDS.map(|kind| kind.classname))
    .chain(
        map_core::instance_parameters::RUNTIME_BRUSH_CLASSES
            .iter()
            .copied(),
    )
}

pub(super) fn portal_class(entity: &Entity) -> Option<&'static str> {
    let class = entity.classname()?;
    PORTALS
        .into_iter()
        .find(|name| class.eq_ignore_ascii_case(name))
}

pub(super) fn classname(entity: &Entity) -> Option<&'static str> {
    let class = entity.classname()?;
    runtime_brush_class(class)
        .or_else(|| portal_class(entity))
        .or_else(|| WaterBox::for_class(class).map(|water| water.classname))
}

pub(crate) fn shape(entity: &Entity) -> Result<Option<Shape>, String> {
    let mut shape = Shape {
        brushes: 0,
        sides: 0,
        geometry_work: 0,
    };
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        if solid.sides.len() > MAX_BRUSH_SIDES {
            return Err(format!(
                "Child brush model exceeds {MAX_BRUSH_SIDES} sides per brush"
            ));
        }
        if solid.sides.iter().any(|side| side.displacement.is_some()) {
            return Err(
                "Child brush models require ordinary convex brushes without terrain".into(),
            );
        }
        shape.brushes += 1;
        shape.sides = shape
            .sides
            .checked_add(solid.sides.len())
            .filter(|sides| *sides <= MAX_SIDES)
            .ok_or("Child brush model exceeds the combined side limit")?;
        shape.geometry_work = shape
            .geometry_work
            .checked_add(solid.sides.len().pow(3))
            .filter(|work| *work <= MAX_GEOMETRY_WORK)
            .ok_or("Child brush model exceeds the geometry-work limit")?;
        if shape.brushes >= MAX_OBJECTS {
            return Err("Child brush model exceeds the combined object limit".into());
        }
    }
    if shape.brushes == 0 {
        return if entity.solids.is_empty() {
            Err("Child brush models require visible ordinary convex brushes".into())
        } else {
            Ok(None)
        };
    }
    Ok(Some(shape))
}

pub(super) fn initial_rotation(entity: &Entity, class: &str) -> Result<Option<DMat3>, String> {
    if class == "func_areaportalwindow" {
        brush_model_pose::initial_window_rotation(&entity.properties.0)
    } else if crate::map::resets_angles(class) {
        brush_model_pose::authored_angles(&entity.properties.0)?;
        Ok(None)
    } else {
        brush_model_pose::initial_rotation(class, &entity.properties.0)
    }
}

pub(super) fn admit(entity: &Entity) -> Result<(), String> {
    let classname = classname(entity).ok_or("Unsupported child brush-model class")?;
    if let Some(kind) = WaterBox::for_class(classname) {
        let travel = water_analog::source_fields(entity, kind)?;
        for (key, value) in entity.properties.iter() {
            field(key)?;
            field(value)?;
            if matches!(travel, water_analog::Travel::Fixed)
                && key.eq_ignore_ascii_case("targetname")
                && !value.is_empty()
            {
                return Err("Stationary child water boxes must be unnamed".into());
            }
        }
        origin(entity)?;
        return Ok(());
    }
    let Some(shape) = shape(entity)? else {
        return Ok(());
    };
    if !entity.extra.is_empty() {
        return Err(format!("Child {classname} cannot have opaque blocks"));
    }
    if entity.classname() != Some(classname) {
        return Err(format!(
            "Child brush model requires canonical classname {classname}"
        ));
    }
    let seen = runtime::checked_fields(entity, classname)?;
    if seen.contains("model") {
        return Err(format!(
            "Child {classname} property model is set by the compiler"
        ));
    }
    if seen.contains("origin") {
        origin(entity)?;
        crate::brush_model_pose::initial_offset(&entity.properties.0)?;
    }
    if portal_class(entity).is_some() {
        if shape.brushes > crate::areas::MAX_PORTAL_BRUSHES {
            return Err(format!(
                "Child {classname} exceeds {} visible portal brushes",
                crate::areas::MAX_PORTAL_BRUSHES
            ));
        }
        if seen.contains("portalnumber")
            || entity
                .properties
                .get("PortalVersion")
                .is_some_and(|version| version.trim() != "1")
        {
            return Err(
                "Remove compiled portalnumber and use PortalVersion 1 for child portals".into(),
            );
        }
        crate::brush_model_pose::require_unparented(&entity.properties.0)?;
    }
    initial_rotation(entity, classname)?;
    if classname == "func_areaportalwindow" {
        let mut report = Report::default();
        crate::areas::windows::normalize(&mut entity.properties.0.clone(), entity.id, &mut report);
        if let Some(error) = report.diagnostics.into_iter().next() {
            return Err(error.message);
        }
        for key in ["target", "BackgroundBModel"] {
            let name = entity.properties.get(key).unwrap_or("");
            if (key == "target" && name.is_empty()) || name.starts_with('!') || name.contains('*') {
                return Err(format!(
                    "Child window portal {key} requires a literal brush-model name"
                ));
            }
        }
    }
    if crate::brush_shadow_casters::request(entity)? {
        stationary_fields(entity)?;
    }
    Ok(())
}

pub(crate) fn admit_stationary(entity: &Entity) -> Result<(), String> {
    stationary_fields(entity)?;
    origin(entity)?;
    Ok(())
}

fn stationary_fields(entity: &Entity) -> Result<(), String> {
    if entity.classname() != Some("func_brush") {
        return Err("Child brush model requires canonical classname func_brush".into());
    }
    if !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err("Brush shadow casters cannot have connections or opaque blocks".into());
    }
    let fields = [
        "classname",
        "origin",
        "angles",
        "spawnflags",
        "vrad_brush_cast_shadows",
        "renderfx",
        "rendermode",
        "disableshadows",
        "disablereceiveshadows",
        "renderamt",
        "rendercolor",
        "targetname",
        "target",
        "parentname",
        "name",
        "globalname",
        "killtarget",
        "lightingorigin",
        "mindxlevel",
        "maxdxlevel",
        "Solidity",
        "StartDisabled",
        "solidbsp",
        "invert_exclusion",
        "InputFilter",
        "excludednpc",
    ];
    let mut seen = 0_u32;
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        let (index, canonical) = fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.eq_ignore_ascii_case(key))
            .ok_or_else(|| format!("Child brush model property {key} is unsupported"))?;
        let bit = 1 << index;
        if seen & bit != 0 {
            return Err(format!("Child brush model repeats property {key}"));
        }
        seen |= bit;
        if key != *canonical {
            return Err(format!(
                "Child brush model requires canonical property {canonical}"
            ));
        }
        let neutral = match key {
            "classname" | "origin" | "angles" => true,
            "spawnflags" => {
                matches!(value.trim().parse::<u32>(), Ok(0 | 2))
            }
            "Solidity"
            | "StartDisabled"
            | "solidbsp"
            | "invert_exclusion"
            | "InputFilter"
            | "renderfx"
            | "rendermode"
            | "disableshadows"
            | "disablereceiveshadows"
            | "mindxlevel"
            | "maxdxlevel" => value.trim().parse::<u32>() == Ok(0),
            "vrad_brush_cast_shadows" => {
                matches!(value.trim().parse::<u32>(), Ok(0 | 1))
            }
            "renderamt" => value.trim().parse::<u32>() == Ok(255),
            "rendercolor" => vector(entity, "rendercolor")? == DVec3::splat(255.0),
            "excludednpc" | "targetname" | "target" | "parentname" | "name" | "globalname"
            | "killtarget" | "lightingorigin" => value.is_empty(),
            _ => unreachable!(),
        };
        if !neutral {
            return Err(format!(
                "Brush shadow casters need neutral {key}. Turn off Shadows for interactive brush models"
            ));
        }
    }
    Ok(())
}

const AXIS_ROUNDOFF: f64 = 1e-12;

pub(super) fn check_window_poses(
    scene: &Vmf,
    work: &mut usize,
    control: &Control,
) -> Result<(), String> {
    let mut windows = Vec::new();
    for entity in scene.entities.iter().filter(|entity| !entity.hidden) {
        names::charge(work, 1, control)?;
        if entity.classname() == Some("func_areaportalwindow")
            && entity.solids.iter().any(|solid| !solid.hidden)
        {
            windows.push(entity);
        }
    }
    if windows.is_empty() {
        return Ok(());
    }
    let mut models = BTreeMap::new();
    for model in scene.entities.iter().filter(|entity| !entity.hidden) {
        names::charge(work, 1, control)?;
        if model.classname() != Some("func_brush")
            || !model.solids.iter().any(|solid| !solid.hidden)
        {
            continue;
        }
        if let Some(name) = model
            .properties
            .get("targetname")
            .filter(|name| !name.is_empty())
        {
            names::charge(work, name.len() + model.properties.0.len(), control)?;
            let rotation =
                crate::brush_model_pose::initial_rotation("func_brush", &model.properties.0)?;
            models
                .entry(name.to_ascii_lowercase())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(rotation));
        }
    }
    for window in windows {
        names::charge(work, window.properties.0.len(), control)?;
        let rotation = crate::brush_model_pose::initial_window_rotation(&window.properties.0)?;
        for key in ["target", "BackgroundBModel"] {
            let Some(name) = window.properties.get(key).filter(|name| !name.is_empty()) else {
                continue;
            };
            names::charge(work, name.len(), control)?;
            let Some(&Some(model)) = models.get(&name.to_ascii_lowercase()) else {
                if rotation.is_some() {
                    return Err(format!(
                        "Rotated child window portal {} needs one local func_brush for {key} {name:?}",
                        window.id
                    ));
                }
                continue;
            };
            if !rotation
                .unwrap_or(DMat3::IDENTITY)
                .abs_diff_eq(model.unwrap_or(DMat3::IDENTITY), AXIS_ROUNDOFF)
            {
                return Err(format!(
                    "Child window portal {} and {key} {name:?} must have matching initial rotations",
                    window.id
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct ModelBounds {
    local: [DVec3; 2],
    pivot: glam::Vec3,
}

impl ModelBounds {
    fn button_moves(self, direction: glam::Vec3, travel: f32) -> bool {
        (self.pivot + direction * travel - self.pivot).length() >= 1.0
    }

    pub(super) fn check_rotation(self, rotation: DMat3) -> Result<(), String> {
        Pose {
            offset: self.pivot.as_dvec3(),
            rotation: Some(rotation),
        }
        .raw_and_stored_bounds(self.local[0], self.local[1])?;
        Ok(())
    }
}

fn helper_rotation(transform: &map_core::edit::Transform) -> DMat3 {
    let r = transform.rotation.map(|degree| degree.rem_euclid(360.0));
    source_angle_basis(DVec3::new(r.y, r.z, r.x))
}

const DOOR_ONE_WAY: u32 = 16;
const DOOR_ROLL: u32 = 64;
const DOOR_PITCH: u32 = 128;

fn spawnflags(entity: &Entity, class: &str) -> Result<u32, String> {
    entity
        .properties
        .get("spawnflags")
        .unwrap_or("0")
        .trim()
        .parse()
        .map_err(|_| format!("Child {class} needs nonnegative integer spawnflags"))
}

pub(super) fn two_way_door(entity: &Entity) -> Result<bool, String> {
    Ok(entity.classname() == Some("func_door_rotating")
        && spawnflags(entity, "func_door_rotating")? & (DOOR_ONE_WAY | DOOR_ROLL | DOOR_PITCH) == 0)
}

pub(super) struct Placement {
    pub native: bool,
    turn_body: bool,
    rotation: DMat3,
    original: DVec3,
    local_motion: bool,
}

impl Placement {
    pub(super) fn new(
        entity: &Entity,
        class: &str,
        graph: &runtime::Graph<'_>,
        transforms: &[map_core::edit::Transform],
        posed: bool,
    ) -> Result<Self, String> {
        let rotation = transforms.iter().map(helper_rotation).product::<DMat3>();
        let rotated = !rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF);
        let parent = entity
            .properties
            .get("parentname")
            .filter(|s| !s.is_empty());
        let parented = parent.is_some();
        let resets = crate::map::resets_angles(class);
        let directional = matches!(class, "trigger_impact" | "trigger_wind");
        let rotor = matches!(
            class,
            "func_door_rotating" | "func_rot_button" | "momentary_rot_button" | "func_rotating"
        );
        let mut local_motion = parented;
        if let Some(name) = parent
            && rotated
        {
            if directional {
                return Err(format!(
                    "Child {class} applies its local direction in world space. Use an unrotated placement or remove its parent"
                ));
            }
            if resets
                || rotor
                || is_linear_mover(class)
                || matches!(class, "func_door" | "func_button")
            {
                local_motion = graph.parent_rotates(name)?;
            }
        }
        let axis_flags = if class == "func_rotating" {
            4 | 8
        } else {
            DOOR_ROLL | DOOR_PITCH
        };
        let turns_axis = rotor
            && oblique(rotation)
            && (!rotation.z_axis.abs_diff_eq(DVec3::Z, AXIS_ROUNDOFF)
                || spawnflags(entity, class)? & axis_flags != 0);
        let native = (resets && local_motion)
            || (brush_model_pose::retains_angles(class)
                && (parented
                    || graph.is_parent(entity)
                    || directional
                    || (posed && class != "func_brush")
                    || turns_axis));
        if rotated && resets && !native && graph.is_parent(entity) {
            let authored =
                source_angle_basis(brush_model_pose::authored_angles(&entity.properties.0)?);
            if !(rotation * authored).abs_diff_eq(authored * rotation, AXIS_ROUNDOFF) {
                return Err(format!(
                    "Child {class} resets its angles before its children spawn. Use zero parent angles or a placement around the same axis"
                ));
            }
        }
        let original = if native {
            brush_model_pose::authored_angles(&entity.properties.0)?
        } else {
            DVec3::ZERO
        };
        let two_way = two_way_door(entity)?;
        if rotated
            && two_way
            && (!rotation.z_axis.abs_diff_eq(DVec3::Z, AXIS_ROUNDOFF)
                || (!local_motion && (original.x != 0.0 || original.z != 0.0)))
        {
            return Err("A two-way child door requires an upright yaw placement and a preserved swing in both directions. Use One-way (spawnflags 16) for a fixed swing".into());
        }
        Ok(Self {
            native,
            // CS:S reverses the full destination angle of a two-way yaw door.
            turn_body: two_way && !local_motion,
            rotation,
            original,
            local_motion,
        })
    }

    pub(super) fn body_transform(
        &self,
        entity: &Entity,
        mut transform: map_core::edit::Transform,
        orientation: &mut DMat3,
    ) -> Result<(map_core::edit::Transform, DVec3), map_core::EditError> {
        let pivot = origin(entity).map_err(map_core::EditError::Invalid)?;
        let target = map_core::transform::transform_point(pivot, transform)?;
        let native = crate::map::origins::native_position;
        transform.pivot = native(pivot).map_err(map_core::EditError::Invalid)?;
        transform.translation =
            native(target).map_err(map_core::EditError::Invalid)? - transform.pivot;
        if !self.turn_body {
            *orientation = helper_rotation(&transform) * *orientation;
            transform.rotation = DVec3::ZERO;
        }
        Ok((transform, target))
    }

    pub(super) fn resolved_rotation(
        &self,
        class: &str,
        entity: &Entity,
    ) -> Result<Option<DMat3>, String> {
        if crate::map::resets_angles(class) {
            return Ok((!self.rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF))
                .then_some(self.rotation));
        }
        brush_model_pose::initial_rotation(class, &entity.properties.0)
    }

    fn orient(&self, entity: &mut Entity, class: &str) -> Result<DVec3, String> {
        if !self.native
            || self.turn_body
            || self.rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF)
        {
            return Ok(self.original);
        }
        let angles = if self.rotation.z_axis.abs_diff_eq(DVec3::Z, AXIS_ROUNDOFF) {
            let yaw = map_core::transform::angles_from_frame(self.rotation)
                .map_err(|error| error.to_string())?
                .y;
            let mut angles = self.original;
            angles.y = (angles.y + yaw) % 360.0;
            if class == "trigger_wind" {
                let direction = (self.original.y.trunc() + yaw).rem_euclid(360.0);
                angles.y = [angles.y, angles.y - 360.0f64.copysign(angles.y)].into_iter()
                    .find(|angle| f64::from(*angle as f32).trunc().rem_euclid(360.0) == direction)
                    .ok_or("Child trigger_wind uses integer yaw. Use a placement that preserves the wind direction")?;
            }
            angles
        } else {
            if class == "trigger_wind" {
                return Err(
                    "Child trigger_wind requires an upright placement for horizontal wind".into(),
                );
            }
            map_core::transform::angles_from_frame(
                self.rotation * source_angle_basis(self.original),
            )
            .map_err(|error| error.to_string())?
        };
        entity.properties.remove("angle");
        entity.properties.set("angles", format_vec3(angles));
        Ok(angles)
    }
}

fn oblique(rotation: DMat3) -> bool {
    rotation
        .to_cols_array()
        .into_iter()
        .any(|v| (v - v.round()).abs() > AXIS_ROUNDOFF)
}

fn preserve_slide(
    entity: &mut Entity,
    class: &str,
    angles: DVec3,
    source: ModelBounds,
    placed: ModelBounds,
) -> Result<(), String> {
    use crate::map::{collision_number, slide_projection};

    let linear = is_linear_mover(class);
    if linear && collision_number(entity, "movedistance")? > 0.0 {
        return Ok(());
    }
    let (original, before) = slide_projection(source.local, angles.as_vec3());
    let (rotated, after) = slide_projection(placed.local, vector(entity, "movedir")?.as_vec3());
    let button = class == "func_button";
    let mut lip = collision_number(entity, "lip")?;
    if button && lip == 0.0 {
        lip = 4.0;
    }
    let travel = before - lip;
    if button && source.button_moves(original, travel) != placed.button_moves(rotated, travel) {
        return Err("Child func_button placement crosses the one-unit movement threshold".into());
    }
    if before == after {
        return Ok(());
    }
    if linear && travel > 0.0 {
        entity.properties.set("movedistance", travel.to_string());
        return Ok(());
    }
    let adjusted = after - travel;
    if !adjusted.is_finite() || after - adjusted != travel || (button && adjusted == 0.0) {
        return Err(format!(
            "Child {class} cannot preserve its slide distance at this rotation. Use a quarter turn or change lip"
        ));
    }
    entity.properties.set("lip", adjusted.to_string());
    Ok(())
}

fn rotate_direction(entity: &mut Entity, key: &str, rotation: DMat3) -> Result<(), String> {
    let angles = vector(entity, key)?;
    if let Some(raw) = entity.properties.get(key)
        && (raw.len() >= crate::brush_model_pose::MAX_INITIAL_POSE_BYTES
            || !raw.is_ascii()
            || raw.contains(['(', ')', '[', ']']))
    {
        return Err(format!(
            "Child brush {key} requires three space-separated angles within 127 ASCII bytes"
        ));
    }
    if !rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF) {
        let basis = source_angle_basis(angles.map(|angle| angle.rem_euclid(360.0)));
        let angles = map_core::transform::angles_from_frame(rotation * basis)
            .map_err(|error| format!("Child brush {key}: {error}"))?;
        entity.properties.set(key, format_vec3(angles));
    }
    Ok(())
}

pub(super) fn transform_motion(
    entity: &mut Entity,
    class: &str,
    placement: &Placement,
    bounds: Option<(ModelBounds, ModelBounds)>,
) -> Result<(), String> {
    let rotation = placement.rotation;
    let orientation = placement.orient(entity, class)?;
    let flags = spawnflags(entity, class)?;
    match class {
        water_analog::WATER_ANALOG_CLASSNAME if entity.properties.get("movedir").is_some() => {
            return rotate_direction(entity, "movedir", rotation);
        }
        _ if is_linear_mover(class) || matches!(class, "func_door" | "func_button") => {
            let angles = vector(entity, "movedir")?;
            if is_linear_mover(class)
                && entity
                    .properties
                    .get("parentname")
                    .is_some_and(|name| !name.is_empty())
                && bounds.is_some_and(|(source, placed)| source.pivot != placed.pivot)
            {
                return Err(format!(
                    "Parented child {class} constructs local travel endpoints from its world origin. Keep its pivot fixed or use an unparented mover"
                ));
            }
            if placement.local_motion {
                return rotate_direction(entity, "movedir", DMat3::IDENTITY);
            }
            rotate_direction(entity, "movedir", rotation)?;
            if let Some((source, placed)) = bounds
                && !(class == "func_button" && flags & 1 != 0)
                && (oblique(rotation)
                    || (placement.native && !rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF)))
            {
                preserve_slide(entity, class, angles, source, placed)?;
            }
            return Ok(());
        }
        "func_conveyor" => return rotate_direction(entity, "movedir", rotation),
        "trigger_push" => return rotate_direction(entity, "pushdir", rotation),
        "func_breakable" | "func_breakable_surf" | "func_physbox" | "func_physbox_multiplayer"
            if entity.properties.get("gibdir").is_some()
                || entity
                    .properties
                    .get("explosion")
                    .is_some_and(|value| value.trim().parse::<u32>() == Ok(2)) =>
        {
            return rotate_direction(entity, "gibdir", rotation);
        }
        _ => {}
    }
    if rotation.abs_diff_eq(DMat3::IDENTITY, AXIS_ROUNDOFF) {
        return Ok(());
    }
    if class == "env_embers" {
        return Err(format!(
            "Child {class} uses brush angles for direction. Use an unrotated placement"
        ));
    }
    if matches!(
        class,
        "func_plat" | "func_platrot" | "func_trackautochange" | "func_trackchange"
    ) && !rotation.z_axis.abs_diff_eq(DVec3::Z, AXIS_ROUNDOFF)
    {
        return Err(format!(
            "Child {class} needs an upright placement for vertical travel"
        ));
    }
    let (x, y, reverse) = match class {
        "func_rotating" => (4, 8, None),
        "func_door_rotating" | "func_rot_button" => (DOOR_ROLL, DOOR_PITCH, None),
        "momentary_rot_button" => (DOOR_ROLL, DOOR_PITCH, Some("distance")),
        "func_platrot" | "func_trackautochange" | "func_trackchange" => (64, 128, Some("rotation")),
        "func_tracktrain" | "func_tanktrain" if flags & 16 == 0 => {
            return Err(format!(
                "Child {class} needs Fixed Orientation (spawnflags 16) in a rotated placement because the train turns to face its track"
            ));
        }
        _ => return Ok(()),
    };
    if (placement.local_motion && placement.native) || placement.turn_body {
        return Ok(());
    }
    let axes = |angles: DVec3| {
        [
            (source_angle_basis(angles).x_axis, x),
            (source_angle_basis(DVec3::Y * angles.y).y_axis, y),
            (DVec3::Z, 0),
        ]
    };
    let index = if flags & x != 0 {
        0
    } else if flags & y != 0 {
        1
    } else {
        2
    };
    let axis = rotation * axes(placement.original)[index].0;
    let mut placed = axes(orientation);
    placed.swap(0, index);
    let mut mapped = flags & !(x | y);
    let Some((unit, bit)) = placed.into_iter().find(|(unit, _)| {
        axis.abs_diff_eq(*unit, AXIS_ROUNDOFF) || axis.abs_diff_eq(-*unit, AXIS_ROUNDOFF)
    }) else {
        return Err(format!(
            "Child {class} cannot encode the placed rotation axis as native roll, pitch or yaw"
        ));
    };
    mapped |= bit;
    if class == "func_door_rotating" && bit == 0 && index != 2 {
        mapped |= DOOR_ONE_WAY;
    }
    if axis.dot(unit) < 0.0 {
        if let Some(key) = reverse {
            if let Some(raw) = entity.properties.get(key) {
                let value = raw
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| format!("Child {class} requires a finite {key}"))?;
                entity.properties.set(key, (-value).to_string());
            }
        } else {
            mapped ^= 2;
        }
    }
    if mapped != flags {
        entity.properties.set("spawnflags", mapped.to_string());
    }
    Ok(())
}

pub(crate) fn origin(entity: &Entity) -> Result<DVec3, String> {
    if entity.properties.get("origin").is_none() {
        return Err("Child brush model requires explicit canonical origin".into());
    }
    let point = vector(entity, "origin")?;
    if point.abs().max_element() > crate::map::MAX_COMPILE_COORD {
        return Err("Child brush model origin exceeds finite Source compile bounds".into());
    }
    Ok(point)
}

fn model_geometry(
    water_box: bool,
    solid: &Solid,
    control: &Control,
) -> Result<BrushGeometry, String> {
    let geometry = checked_solid_geometry_controlled(solid, control)?;
    if water_box {
        water_analog::check_box(&geometry)?;
    }
    Ok(geometry)
}

pub(super) fn check_source(entity: &Entity, control: &Control) -> Result<(), String> {
    if portal_class(entity).is_some() && entity.properties.get("origin").is_some() {
        origin(entity)?;
    }
    let water_box = water_analog::declared(entity).is_some();
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        model_geometry(water_box, solid, control)?;
    }
    Ok(())
}

pub(super) fn plan_origin(
    materials: &mut Materials<'_>,
    entity: &Entity,
    control: &Control,
    brush_texture_shadows: bool,
    sources: &BuildMaterialSources,
    checked_cutouts: &mut std::collections::BTreeSet<usize>,
) -> Result<crate::map::origins::OriginPlan, String> {
    let mut report = Report::default();
    let plan = crate::map::origins::prepare_origins(materials, entity, &mut report, control)?;
    if let Some(error) = report
        .diagnostics
        .iter()
        .find(|error| error.level == crate::Level::Error)
    {
        return Err(format!(
            "{}: {}",
            error.object.as_deref().unwrap_or("entity"),
            error.message
        ));
    }
    let policy = MaterialPolicy::new(entity, brush_texture_shadows);
    if policy.portal && !plan.volumes.is_empty() {
        return Err("Area portals compile into the world and cannot contain origin brushes".into());
    }
    if plan.position.is_none() && policy.caster {
        return Err(
            "Brush shadow casters require an explicit origin or one visible resolved origin brush"
                .into(),
        );
    }
    let mut remaining = 0;
    for solid in entity
        .solids
        .iter()
        .filter(|solid| !solid.hidden && !plan.volumes.contains(&solid.id))
    {
        remaining += 1;
        validate_solid_materials(materials, solid, policy, control, sources, checked_cutouts)
            .map_err(|error| format!("Child brush-model material: solid {}: {error}", solid.id))?;
    }
    if remaining == 0 {
        return Err(
            "An origin brush requires compiled brush geometry in the same runtime entity".into(),
        );
    }
    Ok(plan)
}

pub(super) fn check_pose(entity: &Entity, control: &Control) -> Result<ModelBounds, String> {
    let pivot = origin(entity)?;
    let native = crate::map::origins::native_position(pivot)?;
    let mut low = DVec3::MAX;
    let mut high = DVec3::MIN;
    let water_box = water_analog::declared(entity).is_some();
    for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        let geometry = model_geometry(water_box, solid, control)?;
        let mins = geometry.mins - pivot;
        let maxs = geometry.maxs - pivot;
        low = low.min(geometry.mins - native);
        high = high.max(geometry.maxs - native);
        if !mins.is_finite()
            || !maxs.is_finite()
            || mins.abs().max(maxs.abs()).max_element() > crate::map::MAX_COMPILE_COORD
        {
            return Err(format!(
                "Child brush model solid {} local coordinates exceed finite Source compile bounds; move its effective origin closer to the brushes",
                solid.id,
            ));
        }
    }
    Ok(ModelBounds {
        local: [low, high],
        pivot: native.as_vec3(),
    })
}

pub(super) fn lower_initial_pose(
    entity: &mut Entity,
    rotation: DMat3,
    control: &Control,
) -> Result<(), String> {
    let pivot = crate::map::origins::native_position(origin(entity)?)?;
    let offset = crate::brush_model_pose::initial_offset(&entity.properties.0)?;
    let pose = crate::brush_model_pose::Pose {
        offset,
        rotation: Some(rotation),
    };
    let translation = offset - rotation * pivot;
    for solid in entity.solids.iter_mut().filter(|solid| !solid.hidden) {
        control.checkpoint()?;
        let geometry = checked_solid_geometry_controlled(solid, control)?;
        pose.raw_and_stored_bounds(geometry.mins - pivot, geometry.maxs - pivot)?;
        for side in &mut solid.sides {
            control.checkpoint()?;
            for point in &mut side.plane.0 {
                *point = pose.point(*point - pivot);
            }
            for axis in [&mut side.u_axis, &mut side.v_axis] {
                axis.axis = rotation * axis.axis;
                axis.offset -= translation.dot(axis.axis) / axis.scale;
            }
        }
        map_core::brush::transform_precise(solid, rotation, translation)
            .map_err(|error| format!("Child brush model solid {}: {error}", solid.id))?;
    }
    entity.properties.set("origin", format_vec3(offset));
    entity.properties.remove("angle");
    entity.properties.set("angles", "0 0 0");
    check_pose(entity, control).map(|_| ())
}

pub(crate) fn ordinary(info: &MaterialInfo) -> bool {
    solid_surface(info, 0)
}

fn solid_surface(info: &MaterialInfo, allowed: i32) -> bool {
    info.contents == contents::SOLID && supported_surface(info, allowed)
}

fn supported_surface(info: &MaterialInfo, allowed: i32) -> bool {
    info.found
        && info.surface & !(surf::NODRAW | surf::NOLIGHT | surf::BUMPLIGHT | allowed) == 0
        && !info.hint
        && !info.skip
        && info.unsupported_flags.is_empty()
}

#[derive(Clone, Copy)]
struct MaterialPolicy {
    water: bool,
    portal: bool,
    caster: bool,
    texture_shadows: bool,
}

impl MaterialPolicy {
    fn new(entity: &Entity, brush_texture_shadows: bool) -> Self {
        Self {
            water: water_analog::declared(entity).is_some(),
            portal: portal_class(entity).is_some(),
            caster: crate::brush_shadow_casters::enabled(&entity.properties.0),
            texture_shadows: brush_texture_shadows && entity.classname() == Some("func_brush"),
        }
    }
}

fn validate_solid_materials(
    materials: &mut Materials<'_>,
    solid: &Solid,
    policy: MaterialPolicy,
    control: &Control,
    sources: &BuildMaterialSources,
    checked_cutouts: &mut std::collections::BTreeSet<usize>,
) -> Result<(), String> {
    let mut water_material = None;
    let allowed = if policy.caster { 0 } else { surf::TRIGGER };
    for side in &solid.sides {
        control.checkpoint()?;
        let index = materials.load(&side.material)?;
        let info = materials.get(index);
        if policy.water {
            let plane = map_core::Plane::from_points(side.plane.0)
                .ok_or_else(|| format!("degenerate plane on water side {}", side.id))?;
            water_analog::check_material(&mut water_material, index, info, plane.normal)?;
            continue;
        }
        if policy.portal {
            let portal = matches!(info.contents, contents::AREAPORTAL | contents::SOLID)
                || info.contents == (contents::WINDOW | contents::TRANSLUCENT);
            if !portal || !supported_surface(info, surf::NOCHOP | surf::TRANS) {
                return Err(format!(
                    "Child area portals need a resolved portal, translucent window or ordinary solid material on every side. Check {}",
                    side.material
                ));
            }
            continue;
        }
        if !policy.caster && info.contents & crate::water::LIQUID_CONTENTS != 0 {
            crate::water::check_standalone_material(info, info.draws, false)?;
            continue;
        }
        if !solid_surface(info, allowed) {
            if policy.texture_shadows && crate::brush_shadow_casters::texture_alpha(info) {
                if checked_cutouts.insert(index) {
                    crate::brush_shadow_casters::validate_material(
                        &side.material.trim().replace('\\', "/").to_ascii_lowercase(),
                        sources,
                        control,
                        true,
                    )?;
                }
                continue;
            }
            return Err(format!(
                "{} requires SOLID body or trigger materials, or supported static LightmappedGeneric texture alpha on func_brush with Brush texture shadows enabled. Separate origin brushes and keep unsupported special surfaces out of the body",
                side.material,
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_materials<'a>(
    entities: impl Iterator<Item = &'a Entity>,
    fs: &GameFs,
    sources: &BuildMaterialSources,
    control: &Control,
    brush_texture_shadows: bool,
) -> Result<(), Diagnostic> {
    let mut materials = Materials::with_build_sources(fs, Requirements::GeometrySemantics, sources);
    let mut checked_cutouts = std::collections::BTreeSet::new();
    for entity in entities {
        let policy = MaterialPolicy::new(entity, brush_texture_shadows);
        for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
            let result = validate_solid_materials(
                &mut materials,
                solid,
                policy,
                control,
                sources,
                &mut checked_cutouts,
            );
            if let Err(message) = result {
                return Err(Diagnostic::error(
                    format!("Child brush-model material: {message}"),
                    Some(format!("solid:{}", solid.id)),
                    entity.origin(),
                ));
            }
        }
    }
    Ok(())
}
