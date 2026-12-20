use std::num::NonZeroUsize;

use glam::{DAffine3, DMat3, DQuat, DVec3};
use rapier3d_f64::na::{Quaternion, Translation3, UnitQuaternion};
use rapier3d_f64::parry::{bounding_volume::BoundingVolume, query};
use rapier3d_f64::prelude::{
    CCDSolver, Collider, ColliderBuilder, ColliderSet, DefaultBroadPhase, GenericJoint,
    GenericJointBuilder, Group, ImpulseJointSet, IntegrationParameters, InteractionGroups,
    IslandManager, Isometry, JointAxesMask, JointAxis, MultibodyJointSet, NarrowPhase,
    PhysicsPipeline, Point, RigidBody, RigidBodyBuilder, RigidBodySet, SharedShape, Vector,
};

use crate::checks::SOURCE_COORDINATE_LIMIT;

pub const STEPS_PER_SECOND: usize = 120;
pub const MIN_SECONDS: f64 = 1.0 / STEPS_PER_SECOND as f64;
pub const MAX_SECONDS: f64 = 10.0;
pub const MAX_BODIES: usize = 1024;
pub const MAX_DYNAMIC_BODIES: usize = 128;
pub const MAX_HULLS: usize = 2048;
pub const MAX_VERTICES_PER_HULL: usize = 256;
pub const MAX_VERTICES: usize = 65_536;
pub const MAX_RIGS: usize = u32::BITS as usize;

const METRES_PER_UNIT: f64 = 0.0254;
const GRAVITY_METRES: f64 = 9.80665;
const FRICTION: f64 = 0.7;
const MAX_MASS_KG: f64 = 1_000_000.0;
const MIN_MASS_KG: f64 = 0.000_001;
const RIGID_TOLERANCE: f64 = 1e-5;
const MAX_FINAL_PENETRATION_UNITS: f64 = 1.0;
const MAX_JOINT_SEPARATION_UNITS: f64 = 2.0;
const MAX_JOINT_ANGLE_ERROR: f64 = 3.0;
const ANGULAR_AXES: [JointAxis; 3] = [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ];

#[derive(Debug, Clone)]
pub struct Body {
    pub pose: DAffine3,
    pub hulls: Vec<Vec<DVec3>>,
    pub mass: Option<f64>,
    pub joint: Option<Joint>,
}

#[derive(Debug, Clone, Copy)]
pub struct Joint {
    pub parent: usize,
    pub bind: DAffine3,
    pub min_degrees: DVec3,
    pub max_degrees: DVec3,
}

struct PreparedBody {
    pose: Isometry<f64>,
    group: InteractionGroups,
}

pub fn validate_pose(bodies: &[Body]) -> Result<(), String> {
    let prepared = prepare_bodies(bodies, &|| false)?;
    check_joints(bodies, |index| &prepared[index].pose)
}

pub fn validate_placement(bodies: &[Body], cancelled: impl Fn() -> bool) -> Result<(), String> {
    let prepared = prepare_bodies(bodies, &cancelled)?;
    check_joints(bodies, |index| &prepared[index].pose)?;
    let colliders = bodies
        .iter()
        .zip(&prepared)
        .enumerate()
        .map(|(index, (body, prepared))| {
            body_collider(body, prepared.group, &cancelled)
                .map_err(|error| format!("Body {index}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let bounds = colliders
        .iter()
        .zip(&prepared)
        .map(|(collider, prepared)| collider.shape().compute_aabb(&prepared.pose))
        .collect::<Vec<_>>();
    for (first, first_body) in prepared.iter().enumerate() {
        checkpoint(&cancelled)?;
        for (second, second_body) in prepared.iter().enumerate().skip(first + 1) {
            if (bodies[first].mass.is_none() && bodies[second].mass.is_none())
                || !first_body.group.test(second_body.group)
                || !bounds[first].intersects(&bounds[second])
            {
                continue;
            }
            let contact = query::contact(
                &first_body.pose,
                colliders[first].shape(),
                &second_body.pose,
                colliders[second].shape(),
                0.0,
            )
            .map_err(|_| format!("Cannot check collision between bodies {first} and {second}"))?;
            if contact.is_some_and(|contact| excessive_penetration(contact.dist)) {
                return Err(format!(
                    "Placement leaves overlapping collision hulls on bodies {first} and {second}"
                ));
            }
        }
    }
    Ok(())
}

pub fn simulate(
    bodies: &[Body],
    seconds: f64,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<DAffine3>, String> {
    if !(MIN_SECONDS..=MAX_SECONDS).contains(&seconds) {
        return Err(format!(
            "Arrangement duration must be {MIN_SECONDS:.6}–{MAX_SECONDS} seconds"
        ));
    }
    let prepared = prepare_bodies(bodies, &cancelled)?;
    if !bodies.iter().any(|body| body.mass.is_some()) {
        return Err("Arrangement requires at least one dynamic body".into());
    }
    let mut rigid = RigidBodySet::new();
    let mut colliders = ColliderSet::new();
    let mut handles = Vec::with_capacity(bodies.len());
    let mut dynamic = Vec::new();
    for (index, (body, prepared)) in bodies.iter().zip(prepared).enumerate() {
        checkpoint(&cancelled)?;
        let collider = body_collider(body, prepared.group, &cancelled)
            .map_err(|error| format!("Body {index}: {error}"))?;
        let builder = match body.mass {
            Some(_) => RigidBodyBuilder::dynamic().ccd_enabled(true),
            None => RigidBodyBuilder::fixed(),
        };
        let handle = rigid.insert(builder.position(prepared.pose).build());
        colliders.insert_with_parent(collider, handle, &mut rigid);
        handles.push(handle);
        if body.mass.is_some() {
            dynamic.push((index, handle));
        }
    }
    let mut joints = ImpulseJointSet::new();
    for (index, body) in bodies.iter().enumerate() {
        if let Some(joint) = body.joint {
            let constraint = joint_constraint(joint)
                .map_err(|error| format!("Joint on body {index}: {error}"))?;
            joints.insert(handles[joint.parent], handles[index], constraint, true);
        }
    }

    let steps = (seconds * STEPS_PER_SECOND as f64).ceil() as usize;
    let dt = seconds / steps as f64;
    let integration = IntegrationParameters {
        dt,
        min_ccd_dt: dt / 100.0,
        num_solver_iterations: NonZeroUsize::new(8).unwrap(),
        max_ccd_substeps: 4,
        ..IntegrationParameters::default()
    };
    let gravity = Vector::new(0.0, 0.0, -GRAVITY_METRES);
    let mut pipeline = PhysicsPipeline::new();
    let mut islands = IslandManager::new();
    let mut broad_phase = DefaultBroadPhase::new();
    let mut narrow_phase = NarrowPhase::new();
    let mut multibody = MultibodyJointSet::new();
    let mut ccd = CCDSolver::new();
    for _ in 0..steps {
        checkpoint(&cancelled)?;
        pipeline.step(
            &gravity,
            &integration,
            &mut islands,
            &mut broad_phase,
            &mut narrow_phase,
            &mut rigid,
            &mut colliders,
            &mut joints,
            &mut multibody,
            &mut ccd,
            None,
            &(),
            &(),
        );
        for &(index, handle) in &dynamic {
            check_state(&rigid[handle]).map_err(|error| format!("Body {index}: {error}"))?;
        }
    }

    for pair in narrow_phase.contact_pairs() {
        checkpoint(&cancelled)?;
        if let Some((_, contact)) = pair.find_deepest_contact()
            && excessive_penetration(contact.dist)
        {
            return Err("Simulation ended with overlapping collision hulls; separate the objects or increase the duration".into());
        }
    }
    check_joints(bodies, |index| rigid[handles[index]].position())?;
    let mut poses = Vec::with_capacity(bodies.len());
    for (index, body) in bodies.iter().enumerate() {
        checkpoint(&cancelled)?;
        let pose = match body.mass {
            Some(_) => source_affine(rigid[handles[index]].position()),
            None => body.pose,
        };
        check_hull_bounds(body, pose).map_err(|error| format!("Body {index}: {error}"))?;
        poses.push(pose);
    }
    Ok(poses)
}

fn prepare_bodies(
    bodies: &[Body],
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<PreparedBody>, String> {
    checkpoint(cancelled)?;
    admit_geometry(bodies)?;
    let groups = collision_groups(bodies)?;
    bodies
        .iter()
        .zip(groups)
        .enumerate()
        .map(|(index, (body, group))| {
            checkpoint(cancelled)?;
            let pose = isometry(body.pose).map_err(|error| format!("Body {index}: {error}"))?;
            check_hull_bounds(body, body.pose).map_err(|error| format!("Body {index}: {error}"))?;
            check_hull_bounds(body, source_affine(&pose))
                .map_err(|error| format!("Body {index}: {error}"))?;
            Ok(PreparedBody { pose, group })
        })
        .collect()
}

fn check_hull_bounds(body: &Body, pose: DAffine3) -> Result<(), &'static str> {
    if !in_source_bounds(pose.translation) {
        return Err("Origin exceeds Source coordinate bounds");
    }
    if body
        .hulls
        .iter()
        .flatten()
        .any(|&vertex| !in_source_bounds(pose.transform_point3(vertex)))
    {
        return Err("Collision hull exceeds Source coordinate bounds");
    }
    Ok(())
}

fn source_affine(pose: &Isometry<f64>) -> DAffine3 {
    let quaternion = pose.rotation.quaternion().coords;
    DAffine3::from_rotation_translation(
        DQuat::from_xyzw(quaternion[0], quaternion[1], quaternion[2], quaternion[3]).normalize(),
        source_vector(&pose.translation.vector),
    )
}

fn check_joints<'a>(
    bodies: &[Body],
    pose_at: impl Fn(usize) -> &'a Isometry<f64>,
) -> Result<(), String> {
    for (index, body) in bodies.iter().enumerate() {
        if let Some(joint) = body.joint {
            check_joint(joint, pose_at(joint.parent), pose_at(index))
                .map_err(|error| format!("Joint on body {index}: {error}"))?;
        }
    }
    Ok(())
}

fn excessive_penetration(distance: f64) -> bool {
    !distance.is_finite() || distance < -MAX_FINAL_PENETRATION_UNITS * METRES_PER_UNIT
}

fn admit_geometry(bodies: &[Body]) -> Result<(), String> {
    if bodies.len() > MAX_BODIES {
        return Err(format!("Arrangement exceeds {MAX_BODIES} bodies"));
    }
    let dynamic = bodies.iter().filter(|body| body.mass.is_some()).count();
    if dynamic > MAX_DYNAMIC_BODIES {
        return Err(format!(
            "Arrangement exceeds {MAX_DYNAMIC_BODIES} dynamic bodies"
        ));
    }
    let mut all_hulls = 0;
    let mut all_vertices = 0;
    for (index, body) in bodies.iter().enumerate() {
        if body
            .mass
            .is_some_and(|mass| !(MIN_MASS_KG..=MAX_MASS_KG).contains(&mass))
        {
            return Err(format!(
                "Body {index} mass must be {MIN_MASS_KG}–{MAX_MASS_KG} kg"
            ));
        }
        all_hulls += body.hulls.len();
        if body.hulls.is_empty() || all_hulls > MAX_HULLS {
            return Err(format!(
                "Arrangement requires collision hulls on every body and at most {MAX_HULLS} hulls"
            ));
        }
        for hull in &body.hulls {
            if !(4..=MAX_VERTICES_PER_HULL).contains(&hull.len()) {
                return Err(format!(
                    "Body {index} collision hull requires 4–{MAX_VERTICES_PER_HULL} vertices"
                ));
            }
            all_vertices += hull.len();
            if all_vertices > MAX_VERTICES {
                return Err(format!(
                    "Arrangement exceeds {MAX_VERTICES} collision vertices"
                ));
            }
        }
    }
    Ok(())
}

fn collision_groups(bodies: &[Body]) -> Result<Vec<InteractionGroups>, String> {
    for (index, body) in bodies.iter().enumerate() {
        if let Some(joint) = body.joint
            && (body.mass.is_none()
                || bodies
                    .get(joint.parent)
                    .is_none_or(|parent| parent.mass.is_none()))
        {
            return Err(format!(
                "Joint on body {index} requires dynamic child and parent bodies"
            ));
        }
    }
    let mut roots = vec![None; bodies.len()];
    for (index, body) in bodies.iter().enumerate() {
        if body.joint.is_none() {
            continue;
        }
        let mut root = index;
        let mut links = 0;
        while let Some(joint) = bodies[root].joint {
            links += 1;
            if links >= MAX_DYNAMIC_BODIES {
                return Err(format!("Joint ancestry on body {index} contains a cycle"));
            }
            root = joint.parent;
        }
        roots[index] = Some(root);
        roots[root] = Some(root);
    }
    let mut next = 0;
    let mut masks = vec![InteractionGroups::all(); bodies.len()];
    for (index, &root) in roots.iter().enumerate() {
        if root == Some(index) {
            if next >= MAX_RIGS {
                return Err(format!("Arrangement exceeds {MAX_RIGS} articulated rigs"));
            }
            let group = Group::from_bits_retain(1 << next);
            masks[index] = InteractionGroups::new(group, !group);
            next += 1;
        }
    }
    Ok(roots
        .into_iter()
        .map(|root| root.map_or_else(InteractionGroups::all, |root| masks[root]))
        .collect())
}

fn body_collider(
    body: &Body,
    groups: InteractionGroups,
    cancelled: &impl Fn() -> bool,
) -> Result<Collider, String> {
    let mut parts = Vec::with_capacity(body.hulls.len());
    for hull in &body.hulls {
        checkpoint(cancelled)?;
        let mut points = Vec::with_capacity(hull.len());
        for &vertex in hull {
            let metres = vertex * METRES_PER_UNIT;
            points.push(Point::new(metres.x, metres.y, metres.z));
        }
        let hull = SharedShape::convex_hull(&points).ok_or("Degenerate convex collision hull")?;
        let volume = hull.mass_properties(1.0).mass();
        if !volume.is_finite() || volume <= 0.0 {
            return Err("Convex collision hull requires positive finite volume".into());
        }
        parts.push((Isometry::identity(), hull));
    }
    let shape = if parts.len() == 1 {
        parts.pop().unwrap().1
    } else {
        SharedShape::compound(parts)
    };
    let mass_properties = if let Some(mass) = body.mass {
        let mut properties = shape.mass_properties(1.0);
        properties.set_mass(mass, true);
        if !properties
            .local_com
            .coords
            .iter()
            .all(|coordinate| coordinate.is_finite())
            || !properties
                .principal_inertia()
                .iter()
                .all(|inertia| inertia.is_finite() && *inertia > 0.0)
            || !properties
                .principal_inertia_local_frame
                .quaternion()
                .coords
                .iter()
                .all(|coordinate| coordinate.is_finite())
        {
            return Err(
                "Dynamic collision hull requires finite mass distribution and positive inertia"
                    .into(),
            );
        }
        properties
    } else {
        Default::default()
    };
    let collider = ColliderBuilder::new(shape)
        .collision_groups(groups)
        .friction(FRICTION)
        .restitution(0.0)
        .mass_properties(mass_properties);
    Ok(collider.build())
}

fn joint_constraint(joint: Joint) -> Result<GenericJoint, String> {
    let mut builder = GenericJointBuilder::new(JointAxesMask::LIN_AXES)
        .local_frame1(isometry(joint.bind)?)
        .local_frame2(Isometry::identity())
        .contacts_enabled(false);
    let mut locked = JointAxesMask::LIN_AXES;
    for (index, axis) in ANGULAR_AXES.into_iter().enumerate() {
        let min = joint.min_degrees[index];
        let max = joint.max_degrees[index];
        if let Some([lo, hi]) = angular_range(min, max)? {
            if lo == 0.0 && hi == 0.0 {
                locked |= JointAxesMask::from(axis);
            } else {
                builder = builder.limits(axis, [lo.to_radians(), hi.to_radians()]);
            }
        }
    }
    Ok(builder.locked_axes(locked).build())
}

fn angular_range(min: f64, max: f64) -> Result<Option<[f64; 2]>, String> {
    if !(-360.0..=360.0).contains(&min) || !(-360.0..=360.0).contains(&max) || min > max {
        return Err("Joint angle limits must be finite, ordered and within ±360 degrees".into());
    }
    if max - min >= 360.0 {
        return Ok(None);
    }
    if min < -180.0 || max > 180.0 {
        return Err("Partial joint angle ranges must fit ±180 degrees".into());
    }
    Ok(Some([min, max]))
}

fn check_joint(joint: Joint, parent: &Isometry<f64>, child: &Isometry<f64>) -> Result<(), String> {
    let frame = parent * isometry(joint.bind)?;
    let relative = frame.inverse() * child;
    if relative.translation.vector.norm() > MAX_JOINT_SEPARATION_UNITS * METRES_PER_UNIT {
        return Err(format!(
            "Joint anchors are farther apart than {MAX_JOINT_SEPARATION_UNITS} Source units"
        ));
    }
    let rotation = relative.rotation.quaternion();
    let shortest_sign = 1.0_f64.copysign(rotation.coords[3]);
    for index in 0..ANGULAR_AXES.len() {
        if let Some([min, max]) = angular_range(joint.min_degrees[index], joint.max_degrees[index])?
        {
            let angle = (shortest_sign * rotation.coords[index])
                .clamp(-1.0, 1.0)
                .asin()
                .to_degrees()
                * 2.0;
            if !(min - MAX_JOINT_ANGLE_ERROR..=max + MAX_JOINT_ANGLE_ERROR).contains(&angle) {
                return Err("Pose exceeds the joint angular limits".into());
            }
        }
    }
    Ok(())
}

fn isometry(pose: DAffine3) -> Result<Isometry<f64>, String> {
    let rotation = pose.matrix3;
    if !pose.is_finite()
        || pose.translation.abs().max_element() > 2.0 * SOURCE_COORDINATE_LIMIT
        || !(rotation.transpose() * rotation).abs_diff_eq(DMat3::IDENTITY, RIGID_TOLERANCE)
        || (rotation.determinant() - 1.0).abs() > RIGID_TOLERANCE
    {
        return Err("Collision pose must be a finite rigid transform".into());
    }
    let q = DQuat::from_rotation_axes(
        rotation.x_axis.normalize(),
        rotation.y_axis.normalize(),
        rotation.z_axis.normalize(),
    );
    let metres = pose.translation * METRES_PER_UNIT;
    Ok(Isometry::from_parts(
        Translation3::new(metres.x, metres.y, metres.z),
        UnitQuaternion::new_normalize(Quaternion::new(q.w, q.x, q.y, q.z)),
    ))
}

fn source_vector(vector: &Vector<f64>) -> DVec3 {
    DVec3::new(vector.x, vector.y, vector.z) / METRES_PER_UNIT
}

fn in_source_bounds(point: DVec3) -> bool {
    point.is_finite() && point.abs().max_element() <= SOURCE_COORDINATE_LIMIT
}

fn check_state(body: &RigidBody) -> Result<(), String> {
    let pose = body.position();
    let rotation_norm = pose.rotation.quaternion().coords.norm_squared();
    if !rotation_norm.is_finite()
        || (rotation_norm - 1.0).abs() > RIGID_TOLERANCE
        || !body
            .linvel()
            .iter()
            .chain(body.angvel().iter())
            .all(|value| value.is_finite())
    {
        return Err("Physics simulation produced an invalid rigid-body state".into());
    }
    if !in_source_bounds(source_vector(&pose.translation.vector)) {
        return Err("Physics simulation moved the body outside Source coordinate bounds".into());
    }
    Ok(())
}

fn checkpoint(cancelled: &impl Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        return Err("Physics arrangement cancelled".into());
    }
    Ok(())
}
