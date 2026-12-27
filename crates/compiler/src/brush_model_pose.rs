use crate::map::{Map, SpawnFrame, resets_angles, spawn_frame, spawn_parent_class};
use glam::{DMat3, DMat4, DVec3};
use map_core::{Plane, fog, query::source_angle_basis};
use source_formats::bsp::{Bsp, MAX_LIGHTING_FACES, Model, lump};
use source_formats::keyvalues::{FlatBlock, FlatBlockLimits, parse_flat_blocks_controlled};

pub(crate) const MAX_INITIAL_POSE_BYTES: usize = 128;
const MAX_NATIVE_POSE_BYTES: usize = MAX_INITIAL_POSE_BYTES - 1;
const MAX_INITIAL_KEY_BYTES: usize = 2047;
const MAX_INITIAL_ANGLE: f64 = 360.0;
const MAX_INITIAL_ENTITIES_BYTES: usize = 16 * 1024 * 1024;
const MAX_INITIAL_ENTITY_PAIRS: usize = 262_144;

pub fn initial_brush_model_transforms(bsp: &Bsp) -> Result<Vec<DMat4>, String> {
    initial_brush_model_transforms_controlled(bsp, &mut || Ok(()))
}

pub(crate) fn read_entities(
    bsp: &Bsp,
    check: &mut dyn FnMut() -> std::io::Result<()>,
) -> std::io::Result<Vec<FlatBlock>> {
    let entity_lump = bsp.lump(lump::ENTITIES);
    if entity_lump.version != 0
        || entity_lump.fourcc != [0; 4]
        || entity_lump.data.len() > MAX_INITIAL_ENTITIES_BYTES
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Unsupported compiled entity metadata or size",
        ));
    }
    parse_flat_blocks_controlled(
        bsp.entities()?,
        FlatBlockLimits {
            max_bytes: MAX_INITIAL_ENTITIES_BYTES,
            max_blocks: MAX_LIGHTING_FACES,
            max_pairs: MAX_INITIAL_ENTITY_PAIRS,
        },
        check,
    )
}

pub fn initial_brush_model_transforms_controlled(
    bsp: &Bsp,
    check: &mut dyn FnMut() -> std::io::Result<()>,
) -> Result<Vec<DMat4>, String> {
    check().map_err(|error| error.to_string())?;
    let model_lump = bsp.lump(lump::MODELS);
    if model_lump.version != 0
        || model_lump.fourcc != [0; 4]
        || model_lump.data.len() / size_of::<Model>() > MAX_LIGHTING_FACES
    {
        return Err("Unsupported compiled model metadata or count".into());
    }
    let models = bsp.records::<Model>().map_err(|error| error.to_string())?;
    let world = models.first().ok_or("Compiled Model0 is unavailable")?;
    if world.origin != [0.0; 3] {
        return Err("Compiled Model0 has a nonzero or invalid origin".into());
    }
    let entities = read_entities(bsp, check).map_err(|error| error.to_string())?;
    let mut transforms = vec![None; models.len()];
    transforms[0] = Some(DMat4::IDENTITY);
    let mut bindings = vec![None; models.len()];
    let mut bounds = vec![None; entities.len()];
    for (index, properties) in entities.iter().enumerate() {
        check().map_err(|error| error.to_string())?;
        let fields = properties
            .iter()
            .filter(|(key, _)| pose_key(key).is_ok_and(|base| base.eq_ignore_ascii_case("model")))
            .collect::<Vec<_>>();
        if !fields.iter().any(|(_, value)| value.starts_with('*')) {
            continue;
        }
        if fields.len() != 1 {
            return Err("Compiled brush model has duplicate or ambiguous model fields".into());
        }
        let (key, value) = fields[0];
        if pose_key(key)?.len() != key.len() {
            return Err("Compiled brush model requires an unaliased model field".into());
        }
        let ordinal = value
            .strip_prefix('*')
            .filter(|ordinal| {
                !ordinal.is_empty() && ordinal.bytes().all(|byte| byte.is_ascii_digit())
            })
            .ok_or("Compiled brush model binding is malformed")?
            .parse::<usize>()
            .map_err(|_| "Compiled brush model binding is out of range")?;
        if ordinal == 0 || ordinal >= models.len() {
            return Err("Compiled brush model binding is out of range".into());
        }
        if bindings[ordinal].replace(index).is_some() {
            return Err("Compiled brush model is bound to more than one entity".into());
        }
        let model = &models[ordinal];
        bounds[index] = Some([
            DVec3::from_array(model.mins.map(f64::from)),
            DVec3::from_array(model.maxs.map(f64::from)),
        ]);
    }
    let mut poses = ModelPoses::new(
        entities
            .iter()
            .zip(bounds)
            .map(|(fields, bounds)| (fields.as_slice(), bounds)),
        &mut |_| check().map_err(|e| e.to_string()),
    )?;
    for (ordinal, binding) in bindings.into_iter().enumerate().skip(1) {
        check().map_err(|error| error.to_string())?;
        let Some(index) = binding else { continue };
        let pose = poses.pose(index, &mut |_| check().map_err(|e| e.to_string()))?;
        let mut transform = pose.rotation.map_or(DMat4::IDENTITY, DMat4::from_mat3);
        transform.w_axis = pose.offset.extend(1.0);
        transforms[ordinal] = Some(transform);
    }
    transforms
        .into_iter()
        .enumerate()
        .map(|(ordinal, transform)| {
            transform.ok_or_else(|| {
                format!("Compiled brush model *{ordinal} has no emitted entity binding")
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Pose {
    pub offset: DVec3,
    pub rotation: Option<DMat3>,
}

impl Pose {
    pub(crate) fn point(self, local: DVec3) -> DVec3 {
        match self.rotation {
            Some(rotation) => rotation * local + self.offset,
            None => local + self.offset,
        }
    }

    pub(crate) fn local_point(self, world: DVec3) -> DVec3 {
        let translated = world - self.offset;
        match self.rotation {
            Some(rotation) => rotation.transpose() * translated,
            None => translated,
        }
    }

    pub(crate) fn normal(self, local: DVec3) -> DVec3 {
        match self.rotation {
            Some(rotation) => rotation * local,
            None => local,
        }
    }

    pub(crate) fn plane(self, local: Plane) -> Plane {
        let normal = self.normal(local.normal);
        Plane {
            normal,
            dist: local.dist + normal.dot(self.offset),
        }
    }

    pub(crate) fn bounds(self, mins: DVec3, maxs: DVec3) -> Result<(DVec3, DVec3), String> {
        if !mins.is_finite() || !maxs.is_finite() || mins.cmpgt(maxs).any() {
            return Err("initial pose requires finite ordered model bounds".into());
        }
        let bounds = if self.rotation.is_none() {
            (mins + self.offset, maxs + self.offset)
        } else {
            let mut bounds = (DVec3::MAX, DVec3::MIN);
            for x in [mins.x, maxs.x] {
                for y in [mins.y, maxs.y] {
                    for z in [mins.z, maxs.z] {
                        let point = self.point(DVec3::new(x, y, z));
                        if !point.is_finite() {
                            return Err("initial pose produces nonfinite model bounds".into());
                        }
                        bounds = (bounds.0.min(point), bounds.1.max(point));
                    }
                }
            }
            bounds
        };
        if !bounds.0.is_finite()
            || !bounds.1.is_finite()
            || bounds.0.abs().max_element() > crate::map::MAX_COMPILE_COORD
            || bounds.1.abs().max_element() > crate::map::MAX_COMPILE_COORD
        {
            return Err(format!(
                "initial model pose bounds exceed the finite Source coordinate limit ±{}",
                crate::map::MAX_COMPILE_COORD,
            ));
        }
        Ok(bounds)
    }

    pub(crate) fn raw_and_stored_bounds(
        self,
        mins: DVec3,
        maxs: DVec3,
    ) -> Result<(DVec3, DVec3), String> {
        let raw = self.bounds(mins, maxs)?;
        let stored = self.bounds(
            crate::emit::stored_vertex(mins),
            crate::emit::stored_vertex(maxs),
        )?;
        Ok((raw.0.min(stored.0), raw.1.max(stored.1)))
    }
}

pub(crate) fn component(token: &str) -> Result<f64, String> {
    let value = token
        .parse::<f64>()
        .map_err(|_| "angle field is not numeric")?;
    let native = value as f32;
    if !value.is_finite() || !native.is_finite() {
        return Err("angle components must fit finite native floats".into());
    }
    let nonzero_mantissa = token
        .split(['e', 'E'])
        .next()
        .unwrap_or(token)
        .bytes()
        .any(|byte| matches!(byte, b'1'..=b'9'));
    if value == 0.0 && nonzero_mantissa {
        return Err("a nonzero angle underflows its source number".into());
    }
    if value != 0.0 && native == 0.0 {
        return Err("a nonzero angle underflows its native float".into());
    }
    if value.abs() > MAX_INITIAL_ANGLE {
        return Err("initial angle components must be within [-360,360] degrees".into());
    }
    Ok(f64::from(native))
}

pub(crate) fn pose_key(key: &str) -> Result<&str, String> {
    if key.len() > MAX_INITIAL_KEY_BYTES {
        return Err("initial brush-model pose keys require at most 2047 bytes".into());
    }
    let trimmed = key.trim_end_matches(' ');
    Ok(trimmed.split_once('#').map_or(trimmed, |(base, _)| base))
}

pub(crate) fn initial_offset(properties: &[(String, String)]) -> Result<DVec3, String> {
    initial_offset_for(properties, "nonzero initial lighting angles")
}

fn initial_offset_for(properties: &[(String, String)], context: &str) -> Result<DVec3, String> {
    let mut field = None;
    for (key, value) in properties {
        let base = pose_key(key)?;
        if !base.eq_ignore_ascii_case("origin") {
            continue;
        }
        if base.len() != key.len() || field.is_some() {
            return Err(format!(
                "{context} require one unaliased unambiguous origin field"
            ));
        }
        field = Some(value);
    }
    let Some(raw) = field else {
        return Ok(DVec3::ZERO);
    };
    if raw.len() > MAX_NATIVE_POSE_BYTES || !raw.is_ascii() {
        return Err("rotated origin fields require at most 127 ASCII payload bytes".into());
    }
    let mut numbers = raw.split_ascii_whitespace();
    let mut offset = DVec3::ZERO;
    for axis in 0..3 {
        let value = numbers
            .next()
            .ok_or("origin field requires three numeric components")?
            .parse::<f64>()
            .map_err(|_| "origin field is not numeric")?;
        let native = value as f32;
        if !value.is_finite() || !native.is_finite() {
            return Err("origin components must fit finite native floats".into());
        }
        offset[axis] = f64::from(native);
    }
    if numbers.next().is_some() {
        return Err("origin field requires three numeric components".into());
    }
    Ok(offset)
}

pub(crate) fn initial_rotation(
    classname: &str,
    properties: &[(String, String)],
) -> Result<Option<DMat3>, String> {
    initial_rotation_for(classname, properties, "func_brush")
}

pub(crate) fn initial_window_rotation(
    properties: &[(String, String)],
) -> Result<Option<DMat3>, String> {
    initial_rotation_for("func_areaportalwindow", properties, "func_areaportalwindow")
}

pub(crate) fn require_unparented(properties: &[(String, String)]) -> Result<(), String> {
    require_unparented_for(properties, "initial poses", "entity")
}

fn require_unparented_for(
    properties: &[(String, String)],
    context: &str,
    subject: &str,
) -> Result<(), String> {
    let mut seen = false;
    let mut parented = false;
    let mut ambiguous = false;
    for (key, value) in properties {
        let base = pose_key(key)?;
        if base.eq_ignore_ascii_case("parentname") {
            ambiguous |= seen || base.len() != key.len();
            seen = true;
            parented |= !value.is_empty();
        }
    }
    if parented || ambiguous {
        return Err(format!(
            "{context} require an unparented {subject} with an unambiguous parentname"
        ));
    }
    Ok(())
}

fn initial_rotation_for(
    classname: &str,
    properties: &[(String, String)],
    allowed_class: &str,
) -> Result<Option<DMat3>, String> {
    let (context, subject) = if allowed_class == "func_areaportalwindow" {
        ("nonzero initial func_areaportalwindow angles", "controller")
    } else {
        ("nonzero initial lighting angles", "model")
    };
    let angles = authored_angles(properties)?;
    if angles == DVec3::ZERO {
        return Ok(None);
    }
    if !classname.eq_ignore_ascii_case(allowed_class)
        && (allowed_class != "func_brush" || !retains_angles(classname))
    {
        return Err(format!("{context} are unsupported on {classname}"));
    }
    let class = single_field(properties, "classname")?.ok_or("Missing pose classname")?;
    if !class.eq_ignore_ascii_case(classname) {
        return Err(format!(
            "{context} require one unambiguous {classname} class"
        ));
    }
    if allowed_class == "func_areaportalwindow" {
        require_unparented_for(properties, context, subject)?;
    }
    initial_offset_for(properties, context)?;
    Ok(Some(source_angle_basis(angles)))
}

pub(crate) fn retains_angles(classname: &str) -> bool {
    spawn_parent_class(classname) == Some(true) && !resets_angles(classname)
}

pub(crate) fn point_frame_angles(
    class: &str,
    fields: &[(String, String)],
) -> Result<DVec3, String> {
    if source_formats::entity_resources::ModelUse::prop(&class.to_ascii_lowercase()).is_none() {
        return authored_angles(fields);
    }
    let angles = match (
        single_field(fields, "angles")?,
        single_field(fields, "angle")?,
    ) {
        (Some(_), Some(_)) => return Err("Use only one angle or angles field".into()),
        (Some(raw), None) => source_formats::vmf::parse_vec3(raw)
            .ok_or("angles must contain finite Pitch Yaw Roll")?,
        (None, Some(raw)) => map_core::query::legacy_point_angles(raw, 0.0)?,
        (None, None) => DVec3::ZERO,
    };
    Ok(angles.as_vec3().as_dvec3())
}

pub(crate) fn authored_angles(properties: &[(String, String)]) -> Result<DVec3, String> {
    let mut field = None;
    for (key, value) in properties {
        let base = pose_key(key)?;
        let count = if base.eq_ignore_ascii_case("angles") {
            3
        } else if base.eq_ignore_ascii_case("angle") {
            1
        } else {
            continue;
        };
        if base.len() != key.len() {
            return Err("suffixed or space-padded angle keys are unsupported".into());
        }
        if field.is_some() {
            return Err("duplicate or coexisting angle/angles fields are unsupported".into());
        }
        field = Some((count, value));
    }
    let Some((count, raw)) = field else {
        return Ok(DVec3::ZERO);
    };
    if raw.len() > MAX_INITIAL_POSE_BYTES || !raw.is_ascii() {
        return Err("angle fields require at most 128 ASCII bytes".into());
    }
    let mut values = [0.0; 3];
    let mut numbers = raw.split_ascii_whitespace();
    for value in &mut values[..count] {
        *value = component(
            numbers
                .next()
                .ok_or("angle field has the wrong component count")?,
        )?;
    }
    if numbers.next().is_some() {
        return Err("angle field has the wrong component count".into());
    }
    if values == [0.0; 3] {
        return Ok(DVec3::ZERO);
    }
    if raw.len() > MAX_NATIVE_POSE_BYTES {
        return Err("nonzero angle fields require at most 127 ASCII payload bytes".into());
    }
    if count != 3 {
        return Err("Nonzero legacy scalar angle is unsupported for an initial pose".into());
    }
    Ok(DVec3::from_array(values))
}

pub(crate) fn single_field<'a>(
    fields: &'a [(String, String)],
    key: &str,
) -> Result<Option<&'a str>, String> {
    let mut value = None;
    for (name, raw) in fields {
        let base = pose_key(name)?;
        if base.eq_ignore_ascii_case(key) && (name != base || value.replace(raw.as_str()).is_some())
        {
            return Err(format!("Ambiguous initial pose {key}"));
        }
    }
    Ok(value)
}

struct Source<'a> {
    fields: &'a [(String, String)],
    bounds: Option<[DVec3; 2]>,
    frame: Option<(SpawnFrame, usize)>,
    valid_parent: bool,
}

pub(crate) struct ModelPoses<'a> {
    sources: Vec<Source<'a>>,
    names: Vec<(&'a str, usize)>,
    name_budget: usize,
}

impl<'a> ModelPoses<'a> {
    pub(crate) fn for_map(
        map: &'a Map<'_>,
        charge: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<Self, String> {
        for entity in &map.entities {
            charge(1 + entity.brushes.len())?;
        }
        Self::new(
            map.entities.iter().enumerate().map(|(index, entity)| {
                let bounds = (index != 0 && !entity.brushes.is_empty())
                    .then(|| map.model_bounds(index).into());
                (entity.properties.as_slice(), bounds)
            }),
            charge,
        )
    }

    fn new(
        input: impl Iterator<Item = (&'a [(String, String)], Option<[DVec3; 2]>)>,
        charge: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mut names = Vec::new();
        let mut sources = Vec::new();
        for (index, (fields, bounds)) in input.enumerate() {
            charge(1 + fields.len())?;
            for (key, value) in fields {
                charge(key.len())?;
                if pose_key(key)?.eq_ignore_ascii_case("targetname") {
                    names.push((value.as_str(), index));
                }
            }
            sources.push(Source {
                fields,
                bounds,
                frame: None,
                valid_parent: false,
            });
        }
        Ok(Self {
            sources,
            names,
            name_budget: fog::MAX_NAME_MATCH_BYTES,
        })
    }

    fn parent(
        &mut self,
        name: &str,
        charge: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<usize, String> {
        fog::validate_parent_target(name, "parentname")?;
        let mut found = None;
        for &(stored, index) in &self.names {
            charge(stored.len() + name.len() + 1)?;
            if map_core::connections::bounded_event_name_matches(
                stored,
                name,
                &mut self.name_budget,
            )? && found.replace(index).is_some()
            {
                return Err(format!("Multiple targets for parentname {name:?}"));
            }
        }
        let index = found.ok_or_else(|| format!("Missing parent {name:?}"))?;
        if index == 0 {
            return Err("parentname cannot refer to worldspawn".into());
        }
        Ok(index)
    }

    fn frame(
        &mut self,
        index: usize,
        path: &mut Vec<usize>,
        charge: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<(SpawnFrame, usize), String> {
        let source = &self.sources[index];
        if path.len() + source.frame.map_or(0, |(_, depth)| depth) > fog::MAX_PARENT_DEPTH {
            return Err(format!(
                "Brush hierarchy exceeds {} parents",
                fog::MAX_PARENT_DEPTH
            ));
        }
        if path.contains(&index) {
            return Err("Cycle in brush parent hierarchy".into());
        }
        let fields = source.fields;
        let bounds = source.bounds;
        if let Some(cached) = source.frame {
            if !path.is_empty() && !source.valid_parent {
                return Err("Ambiguous or unsupported parent entity".into());
            }
            return Ok(cached);
        }
        for (key, value) in fields {
            charge((key.len() + value.len() + 1) * 3)?;
        }
        let class = single_field(fields, "classname")?.ok_or("Missing pose classname")?;
        let valid_parent = spawn_parent_class(class) == Some(bounds.is_some())
            && matches!(single_field(fields, "targetname"), Ok(Some(_)));
        if !path.is_empty() && !valid_parent {
            return Err(format!(
                "Ambiguous targetname or unsupported parent class or geometry for {class}"
            ));
        }
        self.sources[index].valid_parent = valid_parent;
        let angles = if bounds.is_some() {
            authored_angles(fields)?
        } else {
            point_frame_angles(class, fields)?
        };
        let binding = fog::fixed_parent_fields(fields)?;
        if bounds.is_some()
            && (angles != DVec3::ZERO || binding.is_some())
            && spawn_parent_class(class) != Some(true)
        {
            return Err(format!(
                "Unsupported initial rotation or parenting for {class}"
            ));
        }
        let (parent, depth) = if let Some(name) = binding {
            let target = self.parent(name, charge)?;
            path.push(index);
            let (parent, depth) = self.frame(target, path, charge)?;
            path.pop();
            (Some(parent), depth + 1)
        } else {
            (None, 0)
        };
        let frame = spawn_frame(
            class,
            fields,
            initial_offset(fields)?,
            angles,
            parent,
            || bounds.ok_or_else(|| format!("{class} has no brush bounds")),
        )?;
        if let Some([mins, maxs]) = bounds {
            charge(16)?;
            Pose::from(frame).raw_and_stored_bounds(mins, maxs)?;
        }
        self.sources[index].frame = Some((frame, depth));
        Ok((frame, depth))
    }

    pub(crate) fn pose(
        &mut self,
        index: usize,
        charge: &mut dyn FnMut(usize) -> Result<(), String>,
    ) -> Result<Pose, String> {
        self.frame(index, &mut Vec::new(), charge)
            .map(|(frame, _)| Pose::from(frame))
    }
}

impl From<SpawnFrame> for Pose {
    fn from(frame: SpawnFrame) -> Self {
        let initial = frame.initial;
        Self {
            offset: initial.translation,
            rotation: (initial.matrix3 != DMat3::IDENTITY).then_some(initial.matrix3),
        }
    }
}
