use map_core::instance_parameters::{binding_name, entity_field, parameter_tokens};
use map_core::light::parameter_name;
use source_formats::fgd::Catalog;
use source_formats::vmf::{Connection, Side};

use super::*;

const MAX_BINDINGS: usize = REPLACEMENT_KEYS.len();
type Used = [bool; MAX_BINDINGS];

#[derive(Clone, Copy)]
struct Binding<'a> {
    name: &'a str,
    value: &'a str,
}

pub(super) struct Bindings<'a> {
    values: [Option<Binding<'a>>; MAX_BINDINGS],
    len: usize,
}

fn replacement_key(key: &str) -> bool {
    key.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("replace"))
}

fn parse_replacement<'a>(
    key: &str,
    value: &'a str,
    template: bool,
) -> Result<Option<Binding<'a>>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    if !REPLACEMENT_KEYS.contains(&key) {
        return Err(
            "Nonempty instance bindings require canonical replace01 through replace10".into(),
        );
    }
    let (token, literal) = value.split_once(' ').ok_or(
        "Instance binding needs a whole $name followed by an ASCII space and literal value",
    )?;
    let name = binding_name(token)
        .ok_or("Instance binding requires a whole $name with 1–64 ASCII identifier bytes")?;
    if !template && parameter_name(literal).is_some() {
        return Err("Unresolved instance forwarding requires an immediately containing parent binding scope".into());
    }
    if literal.trim().is_empty() {
        return Err("Supply a nonempty value after the instance binding name".into());
    }
    field(value)?;
    field(literal)?;
    Ok(Some(Binding {
        name,
        value: literal,
    }))
}

pub(super) fn replacement(key: &str, value: &str, template: bool) -> Result<(), String> {
    parse_replacement(key, value, template).map(|_| ())
}

pub(super) fn validate_vector_template(key: &str, value: &str) -> Result<(), String> {
    for (index, component) in source_formats::vmf::numeric_tokens(value).enumerate() {
        if index >= 3 {
            return Err(format!(
                "Instance {key} must resolve to exactly three coordinates"
            ));
        }
        if parameter_name(component).is_some() {
            continue;
        }
        let number = component
            .parse::<f64>()
            .ok()
            .filter(|number| (*number as f32).is_finite())
            .ok_or_else(|| {
                format!(
                    "Instance {key} needs a finite number or a parameter in place of {component}"
                )
            })?;
        if key.eq_ignore_ascii_case("origin") && number.abs() > crate::map::MAX_COMPILE_COORD {
            return Err("Instance origin exceeds Source compile bounds".into());
        }
    }
    Ok(())
}

fn hidden_brush(entity: &Entity) -> bool {
    !entity.solids.is_empty()
        && entity.solids.iter().all(|solid| solid.hidden)
        && (map_core::brush::is_detail(entity)
            || brush_models::is_model(entity)
            || visclusters::is_helper(entity)
            || occluders::is_helper(entity))
}

fn malformed_parameter(entity: &Entity) -> Option<(&str, String)> {
    let class = entity.classname()?;
    let sprite = class.eq_ignore_ascii_case("env_sprite");
    if !sprite && !overlays::is_helper(entity) {
        return None;
    }
    let (key, _) = entity.properties.iter().find(|(key, value)| {
        if !value.contains('$') {
            return false;
        }
        let field = key.split_once('#').map_or(*key, |(base, _)| base);
        let supported = if sprite {
            entity_field("env_sprite", field).is_some()
        } else {
            field.eq_ignore_ascii_case("material")
        };
        supported && entity_parameter(class, key, value).is_none()
    })?;
    Some((
        key,
        format!(
            "{class} {} requires a valid $identifier in {key}.",
            entity.id
        ),
    ))
}

fn script_input(name: &str) -> bool {
    let name = name.trim();
    map_core::connections::runs_script(name) || name.eq_ignore_ascii_case("CallScriptFunction")
}

fn script_property(key: &str) -> bool {
    key.eq_ignore_ascii_case("vscripts") || key.eq_ignore_ascii_case("thinkfunction")
}

fn connection_parameter(connection: &Connection) -> Option<&str> {
    let mut script = false;
    for (index, field) in connection.fields().enumerate() {
        if index == 1 {
            script = script_input(field);
        }
        if !(index == 2 && script)
            && let Some(name) = parameter_name(field)
        {
            return Some(name);
        }
    }
    None
}

fn parameter(entity: &Entity, child: bool) -> Option<(&str, &str)> {
    if hidden_brush(entity) || declarations::is_declaration(entity) {
        return None;
    }
    let class = entity.classname()?;
    let nested = is_instance(entity);
    for (key, value) in entity.properties.iter() {
        if !value.contains('$') || script_property(key) {
            continue;
        }
        if nested && replacement_key(key) {
            if let Some((_, operand)) = value.split_once(' ')
                && let Some(name) = parameter_name(operand)
            {
                return Some((key, name));
            }
        } else if let Some(name) = parameter_name(value)
            && (child || entity_parameter(class, key, value).is_some() || runtime_class(class))
        {
            return Some((key, name));
        }
    }
    entity.connections.iter().flatten().find_map(|connection| {
        parameter_name(&connection.output)
            .or_else(|| connection_parameter(connection))
            .map(|name| (connection.output.as_str(), name))
    })
}

pub fn unresolved_parameter(entity: &Entity) -> Option<(&str, String)> {
    if let Some(error) = malformed_parameter(entity) {
        return Some(error);
    }
    let (key, name) = parameter(entity, false)?;
    Some((
        key,
        format!(
            "Entity {} needs an instance binding for {key} (${name}). Compile the containing map.",
            entity.id
        ),
    ))
}

pub(super) fn has_parameters(entity: &Entity) -> bool {
    parameter(entity, true).is_some()
}

pub(super) fn visible_solids(vmf: &Vmf) -> impl Iterator<Item = &Solid> {
    vmf.world
        .solids
        .iter()
        .chain(
            vmf.entities
                .iter()
                .filter(|entity| !entity.hidden)
                .flat_map(|entity| &entity.solids),
        )
        .filter(|solid| !solid.hidden)
}

pub(super) fn needs_bindings(vmf: &Vmf) -> bool {
    vmf.entities
        .iter()
        .any(|entity| !entity.hidden && has_parameters(entity))
        || visible_solids(vmf)
            .flat_map(|solid| &solid.sides)
            .any(|side| parameter_name(&side.material).is_some())
}

pub fn unresolved_material(solid: u32, side: &Side) -> Option<String> {
    let name = parameter_name(&side.material)?;
    Some(format!(
        "Brush {solid} side {} needs an instance binding for material ${name}. Compile the containing map.",
        side.id
    ))
}

fn validate_material(value: &str, work: &mut usize, control: &Control) -> Result<(), String> {
    charge(work, value.len() * 2, control)?;
    let path = source_formats::gamefs::asset_relative(value).map_err(|error| error.to_string())?;
    if value.trim() != value
        || value.chars().any(char::is_control)
        || value.contains(['*', '?'])
        || value
            .split(['/', '\\'])
            .any(|part| part.is_empty() || part == ".")
        || path.starts_with("materials/")
        || path.ends_with(".vmt")
        || path.ends_with(".vtf")
    {
        return Err("Use a relative material name without wildcards, empty components, surrounding whitespace, materials/ or a .vmt or .vtf extension".into());
    }
    source_formats::keyvalues::validate_string(value).map_err(|error| error.to_string())
}

fn charge(work: &mut usize, amount: usize, control: &Control) -> Result<(), String> {
    control.checkpoint()?;
    *work = work
        .checked_add(amount)
        .filter(|value| *value <= MAX_GEOMETRY_WORK)
        .ok_or("Instance bindings exceed the shared geometry-work limit")?;
    Ok(())
}

impl<'a> Bindings<'a> {
    pub fn new(helper: &'a Entity) -> Result<Self, String> {
        Self::read(helper, false)
    }

    pub fn validate_template(helper: &'a Entity) -> Result<(), String> {
        Self::read(helper, true).map(|_| ())
    }

    fn read(helper: &'a Entity, template: bool) -> Result<Self, String> {
        let mut result = Self {
            values: [None; MAX_BINDINGS],
            len: 0,
        };
        for (key, value) in helper
            .properties
            .iter()
            .filter(|(key, _)| replacement_key(key))
        {
            let Some(binding) = parse_replacement(key, value, template)? else {
                continue;
            };
            if result.get(binding.name).is_some() {
                return Err(format!("Instance repeats binding ${}", binding.name));
            }
            if result.len == MAX_BINDINGS {
                return Err("Instance exceeds ten literal bindings".into());
            }
            result.values[result.len] = Some(binding);
            result.len += 1;
        }
        Ok(result)
    }

    fn get(&self, name: &str) -> Option<(usize, Binding<'a>)> {
        self.values[..self.len]
            .iter()
            .enumerate()
            .find_map(|(index, binding)| {
                binding
                    .filter(|binding| binding.name.eq_ignore_ascii_case(name))
                    .map(|binding| (index, binding))
            })
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn unsupported(&self, value: &str) -> Result<(), String> {
        for (_, name) in parameter_tokens(value) {
            if self.get(name).is_some() {
                return Err(format!(
                    "Instance binding ${name} cannot change property names, classes or world settings"
                ));
            }
        }
        Ok(())
    }

    fn substitute(&self, value: &str, used: &mut Used) -> Result<Option<String>, String> {
        let mut result = String::new();
        let mut start = 0;
        for (offset, name) in parameter_tokens(value) {
            let (index, binding) = self
                .get(name)
                .ok_or_else(|| format!("Missing immediate binding ${name}"))?;
            append(&mut result, &value[start..offset])?;
            append(&mut result, binding.value)?;
            start = offset + name.len() + 1;
            used[index] = true;
        }
        if start == 0 {
            return Ok(None);
        }
        append(&mut result, &value[start..])?;
        field(value)?;
        field(&result)?;
        Ok(Some(result))
    }

    fn property(
        &self,
        class: &str,
        key: &str,
        value: &str,
        used: &mut Used,
    ) -> Result<Option<String>, String> {
        self.unsupported(key)?;
        if key.eq_ignore_ascii_case("classname") {
            self.unsupported(value)?;
            return Ok(None);
        }
        if script_property(key) {
            return Ok(None);
        }
        if class.eq_ignore_ascii_case("func_instance") && replacement_key(key) {
            let Some(binding) = parse_replacement(key, value, true)? else {
                return Ok(None);
            };
            let Some(effective) = self.substitute(binding.value, used)? else {
                return Ok(None);
            };
            let mut forwarded = format!("${} ", binding.name);
            append(&mut forwarded, &effective)?;
            return Ok(Some(forwarded));
        }
        self.substitute(value, used)
    }

    fn connection(
        &self,
        connection: &Connection,
        used: &mut Used,
    ) -> Result<Option<String>, String> {
        if parameter_name(&connection.output).is_some() {
            return Err(
                "Use a literal output name. Bind parameters in its connection value".into(),
            );
        }
        if connection_parameter(connection).is_none() {
            return Ok(None);
        }
        field(&connection.output)?;
        field(&connection.value)?;
        let whole = binding_name(&connection.value).is_some();
        let value = if whole {
            self.substitute(&connection.value, used)?.unwrap()
        } else {
            let separator = map_core::connections::separator(connection);
            let mut result = String::new();
            let mut script = false;
            for (index, part) in connection.fields().enumerate() {
                if index != 0 {
                    result.push(separator);
                }
                let replaced = if index == 2 && script {
                    None
                } else {
                    self.substitute(part, used)?
                };
                let part = replaced.as_deref().unwrap_or(part);
                if part.contains([separator, '\u{1b}']) {
                    return Err("A connection binding cannot insert a field separator".into());
                }
                if index == 1 {
                    script = script_input(part);
                }
                append(&mut result, part)?;
            }
            result
        };
        let resolved = Connection {
            output: connection.output.clone(),
            value,
        };
        let spec = map_core::connections::parse(&resolved)?;
        if whole && script_input(&spec.input) {
            return Err("Write script commands literally in the connection".into());
        }
        spec.validate(map_core::connections::separator(&resolved))?;
        Ok(Some(resolved.value))
    }

    pub fn apply_child(
        &self,
        child: &mut Vmf,
        source_bytes: usize,
        definitions: &Catalog,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
        let scan = source_bytes
            .checked_mul(self.len + 2)
            .ok_or("Instance binding scan-work overflow")?;
        charge(work, scan, control)?;
        let mut used = [false; MAX_BINDINGS];
        for (key, value) in child.world.properties.iter() {
            control.checkpoint()?;
            self.unsupported(key)?;
            self.unsupported(value)?;
        }
        for solid in &mut child.world.solids {
            self.apply_solid(solid, &mut used, work, control)?;
        }
        for entity in &mut child.entities {
            control.checkpoint()?;
            if entity.hidden || hidden_brush(entity) || declarations::is_declaration(entity) {
                continue;
            }
            if let Some((_, error)) = malformed_parameter(entity) {
                return Err(error.into());
            }
            self.apply_entity(entity, &mut used, definitions, work, control)
                .map_err(|error| {
                    error.within(format!(
                        "Child {} {}",
                        entity.classname().unwrap_or("entity"),
                        entity.id
                    ))
                })?;
        }
        for (index, binding) in self.values[..self.len].iter().enumerate() {
            if !used[index] {
                return Err(format!(
                    "Instance binding ${} is unused by visible child materials, entity fields, connections or forwarding helpers",
                    binding.unwrap().name
                ).into());
            }
        }
        Ok(())
    }

    fn apply_solid(
        &self,
        solid: &mut Solid,
        used: &mut Used,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), String> {
        if solid.hidden {
            return Ok(());
        }
        for side in &mut solid.sides {
            control.checkpoint()?;
            let context = |error| format!("Brush {} side {} material: {error}", solid.id, side.id);
            let Some(material) = self.substitute(&side.material, used).map_err(context)? else {
                continue;
            };
            validate_material(&material, work, control).map_err(context)?;
            side.material = material;
        }
        Ok(())
    }

    fn apply_entity(
        &self,
        entity: &mut Entity,
        used: &mut Used,
        definitions: &Catalog,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), NameError> {
        let class = entity.classname().unwrap_or_default();
        field(class)?;
        let class = class.to_owned();
        let nested = is_instance(entity);
        let mut changed = false;
        for (key, value) in &mut entity.properties.0 {
            control.checkpoint()?;
            let key = key.as_str();
            field(key)?;
            let context = |error: String| {
                let message = format!("{key}: {error}");
                if nested && matches!(key, "targetname" | "name" | "fixup_style") {
                    NameError::unusable(message)
                } else {
                    message.into()
                }
            };
            let Some(resolved) = self.property(&class, key, value, used).map_err(context)? else {
                continue;
            };
            charge(work, resolved.len(), control)?;
            if nested && matches!(key, "targetname" | "name") {
                validate_fixup_name(&resolved)
                    .map_err(|error| context(format!("{value}: {error}")))?;
            }
            if key.eq_ignore_ascii_case("spawnflags") {
                resolved.trim().parse::<u32>().map_err(|_| {
                    context(format!("{value} requires a nonnegative 32-bit integer"))
                })?;
            }
            if !nested && entity_parameter(&class, key, value).is_none() {
                validate_defined_field(definitions, &class, key, &resolved, work, control)
                    .map_err(context)?;
            } else if entity_field(&class, key) == Some("material") {
                validate_material(&resolved, work, control).map_err(context)?;
            }
            if matches!(class.as_str(), "light" | "light_spot") && key.eq_ignore_ascii_case("style")
            {
                resolved
                    .trim()
                    .parse::<u8>()
                    .map_err(|_| context(format!("{value} requires a whole number")))?;
            }
            *value = resolved;
            changed = true;
        }
        if changed && overlays::is_helper(entity) {
            charge(work, overlays::POSE_WORK, control)?;
        }
        for connection in entity.connections.iter_mut().flatten() {
            control.checkpoint()?;
            let Some(resolved) = self
                .connection(connection, used)
                .map_err(|error| format!("{} connection: {error}", connection.output))?
            else {
                continue;
            };
            charge(work, resolved.len(), control)?;
            connection.value = resolved;
        }
        for solid in &mut entity.solids {
            self.apply_solid(solid, used, work, control)?;
        }
        Ok(())
    }
}

fn validate_defined_field(
    definitions: &Catalog,
    classname: &str,
    key: &str,
    value: &str,
    work: &mut usize,
    control: &Control,
) -> Result<(), String> {
    charge(work, classname.len(), control)?;
    let class = definitions.class(classname);
    let class =
        class.ok_or_else(|| format!("Load the FGD for {classname} before binding this field"))?;
    charge(
        work,
        class.properties.len().saturating_mul(key.len() + 1),
        control,
    )?;
    let property = class
        .property(key)
        .ok_or("This field has no type in the loaded FGD")?;
    if property.read_only {
        return Err("Cannot bind a read-only FGD field".into());
    }
    charge(
        work,
        property.choices.len().saturating_mul(value.len() + 1),
        control,
    )?;
    property.validate(value)?;
    if matches!(property.kind.as_str(), "material" | "decal") {
        validate_material(value, work, control)?;
    }
    Ok(())
}

fn append(output: &mut String, part: &str) -> Result<(), String> {
    if output.len().saturating_add(part.len()) > MAX_FIELD_BYTES {
        return Err(format!(
            "Expanded instance value exceeds {MAX_FIELD_BYTES} bytes"
        ));
    }
    output.push_str(part);
    Ok(())
}
