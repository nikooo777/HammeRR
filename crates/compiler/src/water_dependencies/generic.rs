use super::{logical_material_path, native_self_bottom};
use crate::materials::LiquidFog;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GenericLiquid {
    Slime,
    Water,
}

impl GenericLiquid {
    fn surface_fields<'a>(self, get: impl Fn(&str) -> Option<&'a str>) -> Result<(), String> {
        if get("$abovewater").is_some_and(|value| value.trim() != "1") {
            return Err("Above-water material requires $abovewater 1 or absent".into());
        }
        if self == Self::Water {
            water_fields(get)?;
        }
        Ok(())
    }

    pub(crate) fn standalone<'a>(
        self,
        name: &str,
        get: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<(), String> {
        self.surface_fields(&get)?;
        if self == Self::Water {
            crate::brush_shadow_casters::opaque_parameters(name, &get)?;
        }
        if get("$bottommaterial")
            .is_some_and(|value| !native_self_bottom(name, "$bottommaterial", value))
            || ["$fogenable", "$underwateroverlay"]
                .iter()
                .any(|key| get(key).is_some_and(|value| value.trim() != "0"))
        {
            return Err("A single-sided liquid requires an above-water surface without a distinct $bottommaterial, fog or underwater overlay".into());
        }
        Ok(())
    }

    pub(crate) fn top<'a>(
        self,
        name: &str,
        get: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<Option<String>, String> {
        self.surface_fields(&get)?;
        let bottom = get("$bottommaterial").ok_or("An explicit $bottommaterial is required")?;
        if native_self_bottom(name, "$bottommaterial", bottom) {
            return if self == Self::Slime {
                Ok(None)
            } else {
                Err("Generic water needs a distinct $bottommaterial".into())
            };
        }
        let bottom = bottom.to_ascii_lowercase();
        logical_material_path(&bottom)
            .map_err(|error| format!("Invalid $bottommaterial {bottom:?}: {error}"))?;
        Ok(Some(bottom))
    }

    pub(crate) fn bottom<'a>(self, get: impl Fn(&str) -> Option<&'a str>) -> Result<(), String> {
        water_fields(&get)?;
        if get("$abovewater").is_some_and(|value| value.trim() != "0") {
            return Err("Below-water material requires $abovewater 0 or absent".into());
        }
        if get("$bottommaterial").is_some() {
            return Err(
                "A distinct below-water material cannot refer to another $bottommaterial".into(),
            );
        }
        if get("$envmap").is_some_and(|value| value.trim().eq_ignore_ascii_case("env_cubemap")) {
            return Err(
                "A distinct generic below-water material cannot bind a runtime env_cubemap".into(),
            );
        }
        if self == Self::Slime {
            LiquidFog::read(get)?;
        }
        Ok(())
    }

    pub(crate) fn opacity<'a>(
        self,
        path: &str,
        get: impl Fn(&str) -> Option<&'a str>,
    ) -> Result<(), String> {
        if self == Self::Slime {
            return crate::brush_shadow_casters::opaque_parameters(path, get);
        }
        let mut blended = false;
        for key in ["$translucent", "$additive"] {
            match get(key).map(str::trim) {
                None | Some("0") => {}
                Some("1") if !blended => blended = true,
                Some("1") => {
                    return Err(format!("Choose either $translucent or $additive: {path}"));
                }
                _ => return Err(format!("{key} requires 0 or 1: {path}")),
            }
        }
        if !blended {
            return crate::brush_shadow_casters::opaque_parameters(path, get);
        }
        if get("$alpha").is_some_and(|raw| {
            !raw.trim()
                .parse::<f64>()
                .is_ok_and(|value| (0.0..=1.0).contains(&value))
        }) {
            return Err(format!(
                "$alpha requires a finite value from 0 to 1: {path}"
            ));
        }
        crate::brush_shadow_casters::opaque_parameters(path, |key| match key {
            "$translucent" | "$additive" | "$alpha" => None,
            _ => get(key),
        })
    }
}

fn water_fields<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<(), String> {
    if get("%compilewater").map(str::trim) != Some("1") || get("%compileslime").is_some() {
        return Err("Generic water requires %compilewater 1 without %compileslime".into());
    }
    if get("$basetexture").is_none_or(|value| value.trim().is_empty()) {
        return Err("Generic water requires an explicit $basetexture".into());
    }
    Ok(())
}
