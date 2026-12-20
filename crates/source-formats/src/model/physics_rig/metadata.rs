use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;
use std::io;

use glam::DVec3;

use super::{PhysicsJoint, invalid};
use crate::keyvalues::{self, Node};

const MAX_NODES: usize = 4096;
const MAX_NAME_BYTES: usize = 128;
const MAX_JOINT_ANGLE: f64 = 180.0;

pub(super) struct Solid {
    pub name: String,
    pub mass: f64,
    pub joint: Option<PhysicsJoint>,
}

struct Body<'a> {
    name: &'a str,
    parent: Option<&'a str>,
    mass: f64,
}

pub(super) fn read(text: &CStr, count: usize) -> io::Result<(Vec<Solid>, bool)> {
    let text = text
        .to_str()
        .map_err(|_| invalid("Physics rig metadata must be UTF-8"))?;
    let nodes = keyvalues::parse_bounded(text, 2, MAX_NODES)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut bodies = Vec::with_capacity(count);
    let mut constraints = vec![None; count];
    let mut animated_friction = None;
    let mut joint_friction = false;
    let mut editparams = false;
    let mut collisionrules = false;
    for node in &nodes {
        let children = node
            .children()
            .ok_or_else(|| invalid("Physics rig metadata requires named blocks"))?;
        match node.key.to_ascii_lowercase().as_str() {
            "solid" if bodies.len() < count => {
                bodies.push(parse_body(children, bodies.len())?);
            }
            "ragdollconstraint" if count > 1 => {
                let (child, joint, friction) = parse_joint(children, count)?;
                joint_friction |= friction;
                if constraints[child].replace(joint).is_some() {
                    return Err(invalid("A PHY ragdoll body has more than one constraint"));
                }
            }
            "collisionrules" if count > 1 && !collisionrules => {
                check_collision_rules(children, count)?;
                collisionrules = true;
            }
            "editparams" if !editparams => {
                editparams = true;
            }
            "break" if count == 1 => {}
            "animatedfriction" if count > 1 && animated_friction.is_none() => {
                animated_friction = Some(uses_animated_friction(children)?);
            }
            _ => {
                return Err(invalid(&format!(
                    "Unsupported, excess or duplicate PHY block {}",
                    node.key
                )));
            }
        }
    }
    if bodies.len() != count {
        return Err(invalid(
            "PHY metadata must describe every native collision body",
        ));
    }
    let mut names = BTreeSet::new();
    let mut solids = Vec::with_capacity(count);
    for (index, (body, joint)) in bodies.iter().zip(constraints).enumerate() {
        if !names.insert(body.name.to_ascii_lowercase()) {
            return Err(invalid("Physics rig body names must be unique"));
        }
        if index != 0 && joint.is_none() {
            return Err(invalid(&format!(
                "PHY body {} has no parent constraint",
                body.name
            )));
        }
        let parent_name = joint.map_or(body.name, |joint| bodies[joint.parent].name);
        if let Some(parent) = body.parent
            && !parent.eq_ignore_ascii_case(parent_name)
        {
            return Err(invalid(&format!(
                "PHY body {} has inconsistent parent metadata",
                body.name
            )));
        }
        solids.push(Solid {
            name: body.name.to_owned(),
            mass: body.mass,
            joint,
        });
    }
    Ok((solids, animated_friction == Some(true) || joint_friction))
}

type Fields<'a> = BTreeMap<String, &'a str>;

fn fields(nodes: &[Node]) -> io::Result<Fields<'_>> {
    let mut result = BTreeMap::new();
    for node in nodes {
        let value = node
            .as_str()
            .ok_or_else(|| invalid("PHY solid and constraint fields must be scalar"))?;
        if result
            .insert(node.key.to_ascii_lowercase(), value)
            .is_some()
        {
            return Err(invalid(&format!("Duplicate PHY field {}", node.key)));
        }
    }
    Ok(result)
}

fn required<'a>(fields: &Fields<'a>, key: &str) -> io::Result<&'a str> {
    fields
        .get(key)
        .copied()
        .ok_or_else(|| invalid(&format!("Missing PHY field {key}")))
}

fn scalar(key: &str, value: &str) -> io::Result<f64> {
    let value = value
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| invalid(&format!("PHY field {key} must be a finite scalar")))?;
    Ok(f64::from(value))
}

fn index(fields: &Fields<'_>, key: &str) -> io::Result<usize> {
    required(fields, key)?
        .parse::<usize>()
        .map_err(|_| invalid(&format!("PHY field {key} must be an unsigned index")))
}

fn valid_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_NAME_BYTES
        && value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
}

fn parse_body(nodes: &[Node], expected: usize) -> io::Result<Body<'_>> {
    let fields = fields(nodes)?;
    if index(&fields, "index")? != expected {
        return Err(invalid(
            "Physics rig solids must be declared in native body index order",
        ));
    }
    let name = required(&fields, "name")?;
    let parent = fields
        .get("parent")
        .copied()
        .filter(|value| !value.is_empty());
    let mass = scalar("mass", required(&fields, "mass")?)?;
    if !valid_name(name) || parent.is_some_and(|name| !valid_name(name)) || mass <= 0.0 {
        return Err(invalid(
            "PHY solid needs a bounded name, valid optional parent and positive mass",
        ));
    }
    for (key, value) in fields {
        match key.as_str() {
            "index" | "name" | "parent" | "mass" => {}
            "surfaceprop" if valid_name(value) => {}
            "damping" | "rotdamping" | "inertia" | "volume" | "massbias"
                if scalar(&key, value)? >= 0.0 => {}
            _ => {
                return Err(invalid(&format!(
                    "Unsupported or invalid PHY solid field {key}"
                )));
            }
        }
    }
    Ok(Body { name, parent, mass })
}

fn uses_animated_friction(nodes: &[Node]) -> io::Result<bool> {
    let fields = fields(nodes)?;
    let read = |key| scalar(key, required(&fields, key)?);
    let minimum = read("animfrictionmin")?;
    let maximum = read("animfrictionmax")?;
    if fields.len() != 5
        || minimum < 0.0
        || maximum < minimum
        || read("animfrictiontimein")? < 0.0
        || read("animfrictiontimeout")? < 0.0
        || read("animfrictiontimehold")? < 0.0
    {
        return Err(invalid("Invalid PHY animated friction limits or timing"));
    }
    Ok(maximum > 0.0)
}

fn parse_joint(nodes: &[Node], count: usize) -> io::Result<(usize, PhysicsJoint, bool)> {
    let fields = fields(nodes)?;
    let parent = index(&fields, "parent")?;
    let child = index(&fields, "child")?;
    if parent >= child || child >= count {
        return Err(invalid(
            "PHY constraints require a valid parent index before the child",
        ));
    }
    let limits = |keys: [&str; 3]| {
        let [x, y, z] = keys;
        Ok::<_, io::Error>(DVec3::new(
            scalar(x, required(&fields, x)?)?,
            scalar(y, required(&fields, y)?)?,
            scalar(z, required(&fields, z)?)?,
        ))
    };
    let min_degrees = limits(["xmin", "ymin", "zmin"])?;
    let max_degrees = limits(["xmax", "ymax", "zmax"])?;
    if !min_degrees.cmple(max_degrees).all()
        || min_degrees.abs().max(max_degrees.abs()).max_element() > MAX_JOINT_ANGLE
    {
        return Err(invalid(
            "PHY joint limits must be ordered within ±180 degrees",
        ));
    }
    let mut friction = false;
    for (key, value) in fields {
        match key.as_str() {
            "parent" | "child" | "xmin" | "xmax" | "ymin" | "ymax" | "zmin" | "zmax" => {}
            "xfriction" | "yfriction" | "zfriction" => {
                let amount = scalar(&key, value)?;
                if amount < 0.0 {
                    return Err(invalid("PHY joint friction cannot be negative"));
                }
                friction |= amount > 0.0;
            }
            _ => {
                return Err(invalid(&format!(
                    "Unsupported or invalid PHY joint field {key}"
                )));
            }
        }
    }
    Ok((
        child,
        PhysicsJoint {
            parent,
            min_degrees,
            max_degrees,
        },
        friction,
    ))
}

fn check_collision_rules(nodes: &[Node], count: usize) -> io::Result<()> {
    let mut pairs = BTreeSet::new();
    let mut enabled = false;
    for node in nodes {
        let value = node
            .as_str()
            .ok_or_else(|| invalid("PHY collision rules must be scalar"))?;
        if node.key.eq_ignore_ascii_case("selfcollisions") && !enabled && matches!(value, "0" | "1")
        {
            enabled = true;
            continue;
        }
        if !node.key.eq_ignore_ascii_case("collisionpair") {
            return Err(invalid("Unsupported PHY collision rule"));
        }
        let (first, second) = value
            .split_once(',')
            .ok_or_else(|| invalid("PHY collision pair needs two body indexes"))?;
        let pair_index = |value: &str| {
            value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|&index| index < count)
                .ok_or_else(|| invalid("PHY collision pair references an unknown body"))
        };
        let first = pair_index(first)?;
        let second = pair_index(second)?;
        if first == second || !pairs.insert((first.min(second), first.max(second))) {
            return Err(invalid("PHY collision pair repeats a body or a pair"));
        }
    }
    Ok(())
}
