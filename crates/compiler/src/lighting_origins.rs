use std::collections::BTreeMap;

use glam::DVec3;
use source_formats::vmf::{Entity, Vmf, parse_vec3};

use crate::{Control, map::MAX_COMPILE_COORD};

enum Named<'a> {
    Missing,
    Unique(&'a Entity),
    Ambiguous,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Binding {
    Helper(u32),
    Missing,
}

impl Binding {
    pub(crate) fn helper(self) -> Result<u32, String> {
        match self {
            Self::Helper(id) => Ok(id),
            Self::Missing => Err("lightingorigin must name one visible local info_lighting".into()),
        }
    }
}

pub(crate) fn point(helper: &Entity) -> Result<DVec3, String> {
    let point = helper
        .properties
        .unique("origin")?
        .and_then(parse_vec3)
        .filter(|point| point.is_finite() && point.abs().max_element() <= MAX_COMPILE_COORD)
        .ok_or("lighting origin is invalid")?;
    Ok(point.as_vec3().as_dvec3())
}

pub(crate) struct Origins<'a> {
    named: BTreeMap<&'a str, Named<'a>>,
}

impl<'a> Origins<'a> {
    pub(crate) fn new(
        vmf: &'a Vmf,
        names: impl IntoIterator<Item = &'a str>,
        control: &Control,
    ) -> Result<Self, String> {
        let mut named: BTreeMap<_, _> = names
            .into_iter()
            .filter(|name| !name.is_empty())
            .map(|name| (name, Named::Missing))
            .collect();
        if named.is_empty() {
            return Ok(Self { named });
        }
        for helper in vmf.entities.iter().filter(|entity| {
            !entity.hidden
                && entity
                    .classname()
                    .is_some_and(|class| class.eq_ignore_ascii_case("info_lighting"))
        }) {
            control.checkpoint()?;
            for name in helper.properties.get_all("targetname") {
                let Some(entry) = named.get_mut(name) else {
                    continue;
                };
                helper
                    .properties
                    .unique("targetname")
                    .map_err(|error| format!("info_lighting entity:{}: {error}", helper.id))?;
                *entry = match entry {
                    Named::Missing => Named::Unique(helper),
                    _ => Named::Ambiguous,
                };
            }
        }
        Ok(Self { named })
    }

    pub(crate) fn resolve(&self, name: Option<&str>) -> Result<Option<DVec3>, String> {
        self.resolve_with_binding(name, None)
    }

    pub(crate) fn resolve_with_binding(
        &self,
        name: Option<&str>,
        binding: Option<&Binding>,
    ) -> Result<Option<DVec3>, String> {
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return Ok(None);
        };
        let expected = binding.copied().map(Binding::helper).transpose()?;
        let helper = match self.named.get(name) {
            Some(Named::Unique(helper)) => helper,
            Some(Named::Ambiguous) => {
                return Err("lightingorigin resolves to multiple info_lighting helpers".into());
            }
            Some(Named::Missing) | None => {
                return Err("lightingorigin must name one visible info_lighting".into());
            }
        };
        if expected.is_some_and(|id| id != helper.id) {
            return Err("lightingorigin does not match its local instance helper".into());
        }
        point(helper)
            .map(Some)
            .map_err(|error| format!("info_lighting entity:{}: {error}", helper.id))
    }
}
