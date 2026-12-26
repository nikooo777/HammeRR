use super::*;

pub(super) fn is_declaration(entity: &Entity) -> bool {
    !entity.hidden
        && entity
            .classname()
            .is_some_and(|name| name.eq_ignore_ascii_case("func_instance_parms"))
}

pub fn parameter_declaration(vmf: &Vmf) -> Result<Option<u32>, Diagnostic> {
    let mut helpers = vmf.entities.iter().filter(|entity| is_declaration(entity));
    let Some(helper) = helpers.next() else {
        return Ok(None);
    };
    let error = |entity: &Entity, reason: String| {
        Diagnostic::error(
            format!("func_instance_parms {}: {reason}", entity.id),
            Some(format!("entity:{}", entity.id)),
            entity
                .origin()
                .filter(|point| crate::map::within_compile_bounds(*point)),
        )
    };
    if let Some(other) = helpers.next() {
        return Err(error(
            other,
            format!(
                "Only one parameter declaration is allowed per VMF. See entity {}",
                helper.id
            ),
        ));
    }
    validate(helper).map_err(|reason| error(helper, reason))?;
    Ok(Some(helper.id))
}

fn validate(entity: &Entity) -> Result<(), String> {
    if !entity.solids.is_empty()
        || !entity.extra.is_empty()
        || entity
            .connections
            .as_ref()
            .is_some_and(|values| !values.is_empty())
    {
        return Err(
            "Parameter declarations cannot carry brushes, connections or extra blocks".into(),
        );
    }
    let mut names = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for (key, value) in entity.properties.iter() {
        field(key)?;
        field(value)?;
        if !keys.insert(key) {
            return Err(format!("Duplicate property {key}"));
        }
        match key {
            "classname" | "origin" | "angles" => continue,
            "spawnflags" if value == "0" => continue,
            _ => {}
        }
        if !key.strip_prefix("parm").is_some_and(|slot| {
            matches!(
                slot,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "10"
            )
        }) {
            return Err(format!(
                "Unsupported property {key}. Use parm1 through parm10"
            ));
        }
        if value.trim().is_empty() {
            continue;
        }
        let (name, kind) = value
            .split_once(' ')
            .and_then(|(name, kind)| {
                map_core::instance_parameters::binding_name(name).map(|name| (name, kind))
            })
            .ok_or_else(|| format!("{key} requires $identifier type"))?;
        if kind.is_empty()
            || !kind
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(format!(
                "{key} requires one type name. Set values on each reference"
            ));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(format!("Duplicate declaration for ${name}"));
        }
    }
    if entity
        .origin()
        .is_none_or(|point| !crate::map::within_compile_bounds(point))
    {
        return Err("Supply a finite origin within compile bounds".into());
    }
    vector(entity, "angles")?;
    Ok(())
}
