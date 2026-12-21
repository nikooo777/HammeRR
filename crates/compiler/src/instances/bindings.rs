use source_formats::vmf::{Properties, Side};

use super::*;

const MAX_BINDINGS: usize = 10;

pub const ENTITY_BINDING_FIELDS: &[(&str, &str, &str)] = &[
    ("env_fog_controller", "fogcolor", "color255"),
    ("env_fog_controller", "fogcolor2", "color255"),
    ("env_fog_controller", "fogdir", "string"),
    ("env_fog_controller", "fogstart", "string"),
    ("env_fog_controller", "fogend", "string"),
    ("env_fog_controller", "fogmaxdensity", "float"),
    ("env_fog_controller", "fogenable", "choices"),
    ("env_fog_controller", "fogblend", "choices"),
    ("env_fog_controller", "fogradial", "choices"),
    ("env_fog_controller", "farz", "string"),
    ("env_fog_controller", "HDRColorScale", "float"),
    ("env_fog_controller", "ZoomFogScale", "float"),
    ("env_fog_controller", "foglerptime", "float"),
    ("env_fog_controller", "use_angles", "choices"),
    ("env_cubemap", "cubemapsize", "choices"),
    ("env_sprite", "model", "sprite"),
    ("env_sprite", "framerate", "string"),
    ("env_sprite", "scale", "string"),
    ("env_sprite", "spawnflags", "flags"),
    ("env_sprite", "GlowProxySize", "float"),
    ("env_sprite", "HDRColorScale", "float"),
    ("env_sprite", "rendermode", "choices"),
    ("env_sprite", "renderfx", "choices"),
    ("env_sprite", "renderamt", "integer"),
    ("env_sprite", "rendercolor", "color255"),
    ("info_overlay", "material", "material"),
    ("info_overlay", "RenderOrder", "integer"),
    ("info_overlay", "StartU", "float"),
    ("info_overlay", "EndU", "float"),
    ("info_overlay", "StartV", "float"),
    ("info_overlay", "EndV", "float"),
    ("info_overlay", "fademindist", "float"),
    ("info_overlay", "fademaxdist", "float"),
    ("light", "style", "choices"),
    ("light_spot", "style", "choices"),
    ("func_brush", "vrad_brush_cast_shadows", "choices"),
    ("func_brush", "spawnflags", "flags"),
];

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
    let canonical = key.len() == 9
        && key.starts_with("replace")
        && matches!(
            &key[7..],
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10"
        );
    if !canonical {
        return Err(
            "Nonempty instance bindings require canonical replace01 through replace10".into(),
        );
    }
    let (token, literal) = value.split_once(' ').ok_or(
        "Instance binding needs a whole $name followed by an ASCII space and literal value",
    )?;
    let name = map_core::light::parameter_name(token)
        .ok_or("Instance binding requires a whole $name with 1–64 ASCII identifier bytes")?;
    if !template && map_core::light::parameter_name(literal).is_some() {
        return Err("Unresolved instance forwarding requires an immediately containing parent binding scope".into());
    }
    if literal.trim().is_empty()
        || (literal.contains('$')
            && !(template && map_core::light::parameter_name(literal).is_some()))
    {
        return Err("Instance bindings require nonempty literals or an exact whole immediate-parent token in a nested helper; recursive and embedded replacements are unsupported".into());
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

fn forwarding_name(value: &str) -> Option<&str> {
    let (_, operand) = value.split_once(' ')?;
    map_core::light::parameter_name(operand)
}

fn has_forwarding(entity: &Entity) -> bool {
    is_instance(entity)
        && entity
            .properties
            .iter()
            .any(|(key, value)| replacement_key(key) && forwarding_name(value).is_some())
}

fn entity_field(classname: &str, key: &str) -> Option<&'static str> {
    ENTITY_BINDING_FIELDS
        .iter()
        .find_map(|&(class, field, kind)| {
            let matches = match class {
                "info_overlay" | "env_cubemap" => {
                    class.eq_ignore_ascii_case(classname) && field == key
                }
                "func_brush" => class == classname && field == key,
                _ => class == classname && field.eq_ignore_ascii_case(key),
            };
            matches.then_some(kind)
        })
}

pub fn entity_parameter<'a>(
    classname: &str,
    key: &str,
    value: &'a str,
) -> Option<(&'a str, &'static str)> {
    use map_core::light::ValueKind;

    if classname == "prop_static" {
        return static_prop_parameter(classname, key, value);
    }
    let name = map_core::light::parameter_name(value)?;
    let kind = match map_core::light::value_kind(classname, key) {
        Some(ValueKind::Color) => "color255",
        Some(ValueKind::HdrGain | ValueKind::SunSpreadAngle) => "float",
        Some(ValueKind::FalloffDistance | ValueKind::AttenuationCoefficient) => "string",
        Some(
            ValueKind::SpotlightAngle
            | ValueKind::SpotlightFocus
            | ValueKind::SpotlightPitch
            | ValueKind::FalloffRadius
            | ValueKind::HardFalloff,
        ) => "integer",
        None => entity_field(classname, key)?,
    };
    Some((name, kind))
}

fn hidden_brush(entity: &Entity) -> bool {
    entity.classname() == Some("func_brush")
        && !entity.solids.is_empty()
        && entity.solids.iter().all(|solid| solid.hidden)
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
            "{class} {} requires a whole $name in {key}. Embedded or malformed replacements are unsupported.",
            entity.id
        ),
    ))
}

pub(super) fn defer_admission(entity: &Entity) -> Result<bool, String> {
    if let Some((_, error)) = malformed_parameter(entity) {
        return Err(error);
    }
    let class = entity.classname().unwrap_or_default();
    if hidden_brush(entity)
        || !entity.properties.iter().any(|(key, value)| {
            map_core::light::parameter_name(value).is_some() && entity_field(class, key).is_some()
        })
    {
        return Ok(false);
    }
    // Resolution copies properties only. Validate the original envelope before each
    // occurrence submits its effective values to the ordinary class validator.
    if (class != "func_brush" && !entity.solids.is_empty())
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|pairs| !pairs.is_empty())
    {
        return Err(format!(
            "Child {class} {} has unexpected brush geometry, opaque blocks or connections",
            entity.id
        ));
    }
    Ok(true)
}

fn parameter(entity: &Entity) -> Option<(&str, &str)> {
    if hidden_brush(entity) {
        return None;
    }
    let class = entity.classname()?;
    entity
        .properties
        .iter()
        .find_map(|(key, value)| entity_parameter(class, key, value).map(|(name, _)| (key, name)))
}

pub fn unresolved_parameter(entity: &Entity) -> Option<(&str, String)> {
    if let Some(error) = malformed_parameter(entity) {
        return Some(error);
    }
    let (key, name) = parameter(entity)?;
    Some((
        key,
        format!(
            "Entity {} needs an instance binding for {key} (${name}). Compile the containing map.",
            entity.id
        ),
    ))
}

pub(super) fn has_parameters(entity: &Entity) -> bool {
    parameter(entity).is_some()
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
        .any(|entity| !entity.hidden && (has_parameters(entity) || has_forwarding(entity)))
        || visible_solids(vmf)
            .flat_map(|solid| &solid.sides)
            .any(|side| map_core::light::parameter_name(&side.material).is_some())
}

pub fn unresolved_material(solid: u32, side: &Side) -> Option<String> {
    let name = map_core::light::parameter_name(&side.material)?;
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

    fn unsupported(&self, value: &str) -> Result<(), String> {
        for suffix in value.split('$').skip(1) {
            let length = suffix
                .bytes()
                .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                .count();
            if let Some((_, binding)) = self.get(&suffix[..length]) {
                return Err(format!(
                    "Instance binding ${} appears outside an immediate supported whole value field",
                    binding.name
                ));
            }
        }
        Ok(())
    }

    pub fn check_child(
        &self,
        child: &Vmf,
        source_bytes: usize,
        template: bool,
        work: &mut usize,
        control: &Control,
    ) -> Result<(), String> {
        if self.len == 0 && !template {
            return Ok(());
        }
        let scan = source_bytes
            .checked_mul(self.len + 2)
            .and_then(|amount| {
                self.values[..self.len]
                    .iter()
                    .try_fold(amount, |amount, binding| {
                        let binding = binding.as_ref()?;
                        amount
                            .checked_add(binding.name.len())?
                            .checked_add(binding.value.len())
                    })
            })
            .ok_or("Instance binding scan-work overflow")?;
        charge(work, scan, control)?;
        let mut used = [false; MAX_BINDINGS];
        for (key, value) in child.world.properties.iter() {
            control.checkpoint()?;
            self.unsupported(key)?;
            self.unsupported(value)?;
        }
        for solid in child.world.solids.iter().filter(|solid| !solid.hidden) {
            self.check_materials(solid, true, &mut used, work, control)?;
        }
        for entity in child.entities.iter().filter(|entity| !entity.hidden) {
            control.checkpoint()?;
            if hidden_brush(entity) {
                continue;
            }
            let nested = is_instance(entity);
            let class = entity.classname().unwrap_or_default();
            for (key, value) in entity.properties.iter() {
                self.unsupported(key)?;
                if let Some((name, kind)) = entity_parameter(class, key, value) {
                    let (index, binding) = self.get(name).ok_or_else(|| {
                        format!(
                            "Child entity {} field {key} is missing immediate binding ${name}",
                            entity.id
                        )
                    })?;
                    if kind == "material" {
                        validate_material(binding.value, work, control).map_err(|error| {
                            format!(
                                "Child overlay {} has an invalid material binding ${name}. {error}",
                                entity.id
                            )
                        })?;
                    }
                    if key.eq_ignore_ascii_case("style") {
                        charge(work, binding.value.len(), control)?;
                        binding.value.trim().parse::<u8>().map_err(|_| {
                            format!(
                                "Child light {} needs a whole number for style ${name}",
                                entity.id
                            )
                        })?;
                    }
                    used[index] = true;
                } else if nested && replacement_key(key) {
                    if let Some(name) = forwarding_name(value) {
                        let (index, _) = self.get(name).ok_or_else(|| {
                            format!(
                                "Child instance {} is missing immediate-parent binding ${name}",
                                entity.id
                            )
                        })?;
                        used[index] = true;
                    }
                } else {
                    self.unsupported(value)?;
                }
            }
            let supported = map_core::brush::is_detail(entity) || brush_models::is_model(entity);
            for solid in entity.solids.iter().filter(|solid| !solid.hidden) {
                self.check_materials(solid, supported, &mut used, work, control)?;
            }
        }
        for (index, binding) in self.values[..self.len].iter().enumerate() {
            if !used[index] {
                return Err(format!(
                    "Instance binding ${} is unused by direct visible child materials, entity fields or forwarding helpers",
                    binding.unwrap().name
                ));
            }
        }
        Ok(())
    }

    fn material(&self, solid: u32, side: &Side) -> Result<Option<(usize, Binding<'a>)>, String> {
        let Some(name) = map_core::light::parameter_name(&side.material) else {
            return Ok(None);
        };
        self.get(name).map(Some).ok_or_else(|| {
            format!(
                "Child brush {solid} side {} material is missing immediate binding ${name}",
                side.id
            )
        })
    }

    fn check_materials(
        &self,
        solid: &Solid,
        supported: bool,
        used: &mut [bool; MAX_BINDINGS],
        work: &mut usize,
        control: &Control,
    ) -> Result<(), String> {
        for side in &solid.sides {
            control.checkpoint()?;
            let Some((index, binding)) = self.material(solid.id, side)? else {
                self.unsupported(&side.material)?;
                continue;
            };
            if !supported {
                return Err(format!(
                    "Child brush {} side {} cannot bind materials outside world, detail or supported stationary model geometry",
                    solid.id, side.id
                ));
            }
            validate_material(binding.value, work, control).map_err(|error| {
                format!(
                    "Child brush {} side {} has an invalid material binding ${}. {error}",
                    solid.id, side.id, binding.name
                )
            })?;
            used[index] = true;
        }
        Ok(())
    }

    pub fn resolve_solid(&self, original: &Solid) -> Result<Solid, String> {
        let mut solid = original.clone();
        for side in &mut solid.sides {
            if let Some((_, binding)) = self.material(solid.id, side)? {
                binding.value.clone_into(&mut side.material);
            }
        }
        Ok(solid)
    }

    fn forwarded<'v>(
        &self,
        key: &str,
        value: &'v str,
    ) -> Result<Option<(&'v str, &'a str)>, String> {
        if !replacement_key(key) {
            return Ok(None);
        }
        let Some(name) = forwarding_name(value) else {
            return Ok(None);
        };
        let (_, binding) = self
            .get(name)
            .ok_or_else(|| format!("Missing immediate-parent binding ${name}"))?;
        let (token, _) = value.split_once(' ').unwrap();
        token
            .len()
            .checked_add(1)
            .and_then(|bytes| bytes.checked_add(binding.value.len()))
            .filter(|bytes| *bytes <= MAX_FIELD_BYTES)
            .ok_or_else(|| {
                format!("Forwarded instance replacement exceeds {MAX_FIELD_BYTES} bytes")
            })?;
        Ok(Some((token, binding.value)))
    }

    pub fn resolve_helper<'e>(
        &self,
        original: &'e Entity,
        work: &mut usize,
        control: &Control,
    ) -> Result<Cow<'e, Entity>, String> {
        if !has_forwarding(original) {
            return Ok(Cow::Borrowed(original));
        }
        helper_template_admission(original)?;
        let mut bytes = 0_usize;
        for (key, value) in original.properties.iter() {
            control.checkpoint()?;
            let length = match self.forwarded(key, value)? {
                Some((token, literal)) => token.len() + 1 + literal.len(),
                None => value.len(),
            };
            bytes = bytes
                .checked_add(key.len())
                .and_then(|bytes| bytes.checked_add(length))
                .ok_or("Instance forwarded helper property-work overflow")?;
        }
        let amount = bytes
            .checked_mul(2)
            .ok_or("Instance forwarded helper copy-work overflow")?;
        charge(work, amount, control)?;
        let mut entity = Entity::new(original.id, "");
        entity.properties.0.clear();
        entity.properties.0.reserve(original.properties.0.len());
        for (key, value) in original.properties.iter() {
            control.checkpoint()?;
            let value = match self.forwarded(key, value)? {
                Some((token, literal)) => format!("{token} {literal}"),
                None => value.to_owned(),
            };
            entity.properties.0.push((key.to_owned(), value));
        }
        helper_admission(&entity)?;
        Ok(Cow::Owned(entity))
    }

    pub fn resolve<'e>(
        &self,
        original: &'e Entity,
        admit: impl FnOnce(&Entity) -> Result<(), String>,
        work: &mut usize,
        control: &Control,
    ) -> Result<Cow<'e, Entity>, String> {
        let Some(properties) = self.resolve_properties(original, work, control)? else {
            return Ok(Cow::Borrowed(original));
        };
        if overlays::is_helper(original) {
            charge(work, overlays::POSE_WORK, control)?;
        }
        let mut entity = Entity::new(original.id, "");
        entity.properties = properties;
        admit(&entity)?;
        Ok(Cow::Owned(entity))
    }

    fn resolve_value<'v>(
        &'v self,
        class: &str,
        key: &str,
        value: &'v str,
    ) -> Result<&'v str, String> {
        let Some((name, _)) = entity_parameter(class, key, value) else {
            return Ok(value);
        };
        self.get(name)
            .map(|(_, binding)| binding.value)
            .ok_or_else(|| format!("Missing immediate binding ${name} for {key}"))
    }

    pub fn resolve_properties(
        &self,
        original: &Entity,
        work: &mut usize,
        control: &Control,
    ) -> Result<Option<Properties>, String> {
        if !has_parameters(original) {
            return Ok(None);
        }
        let classname = original.classname().unwrap_or("");
        let bytes = original
            .properties
            .iter()
            .try_fold(0_usize, |bytes, (key, value)| {
                let value = self.resolve_value(classname, key, value)?;
                bytes
                    .checked_add(key.len())
                    .and_then(|bytes| bytes.checked_add(value.len()))
                    .ok_or_else(|| "Instance effective property-work overflow".to_owned())
            })?;
        let amount = bytes
            .checked_mul(2)
            .ok_or("Instance effective copy-work overflow")?;
        charge(work, amount, control)?;
        let mut properties = Vec::with_capacity(original.properties.0.len());
        for (key, value) in original.properties.iter() {
            control.checkpoint()?;
            let value = self.resolve_value(classname, key, value)?;
            properties.push((key.to_owned(), value.to_owned()));
        }
        Ok(Some(Properties(properties)))
    }
}
