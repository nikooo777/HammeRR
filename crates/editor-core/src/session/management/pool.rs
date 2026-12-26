use super::{
    LiquidField, ManagedProperty, ObjectId, Properties, PropertyChange, PropertyTarget,
    PropertyValue, Session, Solid,
};
use crate::inspector::{Control, liquid_field};

pub(super) fn removal_only(
    session: &Session,
    target: &PropertyTarget,
) -> Result<Option<String>, String> {
    let PropertyTarget::Pool(id) = target else {
        return Ok(None);
    };
    let (owner, solid) =
        map_core::subobject::solid(&session.document, *id).map_err(|error| error.to_string())?;
    let vmf = session.document.vmf();
    map_core::liquid::validate_blocks(&solid.extra)?;
    map_core::liquid::validate_blocks(&vmf.world.extra)?;
    let eligible = match owner {
        ObjectId::Entity(_) => Err("Only world brushes can use pool settings.".into()),
        ObjectId::Solid(_) => compiler::validate_pool_brush(vmf, solid, session.game()),
    };
    match eligible {
        Ok(()) => Ok(None),
        Err(message)
            if LiquidField::ALL
                .iter()
                .any(|field| solid.extra_properties.get(field.key()).is_some()) =>
        {
            Ok(Some(message))
        }
        Err(message) => Err(message),
    }
}

pub(super) fn edit(
    solid: &Solid,
    world: &Properties,
    changes: &[PropertyChange],
    removal_only: Option<&str>,
) -> Result<Properties, String> {
    if let Some(reason) = removal_only
        && changes
            .iter()
            .any(|change| !matches!(change, PropertyChange::Remove { .. }))
    {
        return Err(format!("{reason} You can only remove overrides."));
    }
    let mut properties = solid.extra_properties.clone();
    for change in changes {
        let field = LiquidField::from_key(change.key())
            .ok_or("Pool settings only accept liquid current and pressure damping.")?;
        let key = field.key();
        let replacement = match change {
            PropertyChange::Set { value, .. } => Some(value.clone()),
            PropertyChange::Remove { .. } => None,
            PropertyChange::Component { index, value, .. } if field == LiquidField::Current => {
                let current = match properties.unique(key)? {
                    Some(stored) => stored.to_owned(),
                    None => world
                        .unique(key)?
                        .map_or_else(|| field.default_value(), str::to_owned),
                };
                field.validate(Some(&current))?;
                Some(super::replace_component(key, &current, *index, *value)?)
            }
            _ => return Err("Set or remove a pool override, or edit a current component.".into()),
        };
        if replacement.is_none() || properties.unique(key).is_err() {
            properties
                .0
                .retain(|(name, _)| !name.eq_ignore_ascii_case(key));
        }
        if let Some(value) = replacement {
            field.validate(Some(&value))?;
            source_formats::keyvalues::validate_string(&value)
                .map_err(|error| format!("{key}: {error}"))?;
            properties.set(key, value);
        }
    }
    Ok(properties)
}

fn value(
    field: LiquidField,
    object: String,
    properties: &Properties,
    inherited: Option<&PropertyValue>,
) -> PropertyValue {
    let key = field.key();
    let stored = properties.get(key).map(str::to_owned);
    let issue = if properties.unique(key).is_err() {
        Some(if inherited.is_some() {
            "Duplicate pool overrides. Enter one value to replace them all or remove the override."
        } else {
            "Duplicate values in World settings. Resolve them before compiling."
        }.to_owned())
    } else if field.validate(stored.as_deref()).is_err() {
        Some(
            if inherited.is_some() {
                "Invalid pool override. Enter a new value or remove the override."
            } else {
                "Invalid value in World settings. Correct it before compiling."
            }
            .to_owned(),
        )
    } else if stored.is_none() {
        inherited.and_then(|value| value.issue.clone())
    } else {
        None
    };
    let effective = if issue.is_some() {
        String::new()
    } else {
        stored
            .clone()
            .or_else(|| inherited.map(|value| value.effective.clone()))
            .unwrap_or_else(|| field.default_value())
    };
    PropertyValue {
        object,
        stored,
        effective,
        default: None,
        issue,
    }
}

pub(super) fn describe(
    id: u32,
    removal_only: Option<&str>,
    properties: &Properties,
    world: &Properties,
) -> Vec<ManagedProperty> {
    LiquidField::ALL
        .into_iter()
        .map(|liquid| {
            let inherited = value(liquid, "world".into(), world, None);
            let mut local = value(liquid, format!("solid:{id}"), properties, Some(&inherited));
            let stored = local.stored.is_some();
            let display = local
                .stored
                .as_ref()
                .or(inherited.stored.as_ref())
                .cloned()
                .unwrap_or_else(|| liquid.default_value());
            let mut field = liquid_field(liquid, liquid.key().into(), display, stored);
            if let Some(reason) = removal_only {
                field.read_only = true;
                if !stored {
                    field.value.clear();
                }
                local.issue = Some(reason.into());
                local.effective.clear();
            }
            if let Some(issue) = &local.issue {
                field.control = Control::Text;
                field.components.clear();
                field.component_labels.clear();
                field.description.push_str(&format!(" {issue}"));
            }
            ManagedProperty {
                field,
                mixed: false,
                mixed_flags: Vec::new(),
                stored_count: usize::from(stored),
                can_reset: false,
                values: vec![local],
                inherited: removal_only.is_none().then_some(inherited),
            }
        })
        .collect()
}
