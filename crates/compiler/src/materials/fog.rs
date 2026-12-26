pub struct LiquidFog {
    pub enabled: bool,
    pub color: [f32; 3],
    pub start: f32,
    pub end: f32,
}

impl LiquidFog {
    pub fn read<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Result<Self, String> {
        let required = |key: &str| {
            get(key)
                .map(str::trim)
                .ok_or_else(|| format!("Underwater fog requires explicit {key}"))
        };
        let number = |key: &str| {
            required(key)?
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("Underwater fog {key} must be finite"))
        };
        let enabled = match required("$fogenable")? {
            "0" => false,
            "1" => true,
            _ => return Err("Underwater fog requires $fogenable 0 or 1".into()),
        };
        let start = number("$fogstart")?;
        let end = number("$fogend")?;
        let range = end - start;
        if range <= 0.0 || !range.is_finite() || !range.recip().is_finite() {
            return Err("Underwater fog needs fogstart < fogend and a finite inverse range".into());
        }
        Ok(Self {
            enabled,
            start,
            end,
            color: fog_color(required("$fogcolor")?)?,
        })
    }
}

pub(crate) fn fog_color(raw: &str) -> Result<[f32; 3], String> {
    let value = raw.trim();
    let (inner, maximum, scale) = if let Some(inner) = value
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    {
        (inner, 1.0, 1.0)
    } else if let Some(inner) = value
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
    {
        (inner, 255.0, 1.0_f32 / 255.0)
    } else {
        return Err("Underwater fog $fogcolor requires a square-bracket normalized or curly-brace byte RGB triple".into());
    };
    let mut values = inner.split_ascii_whitespace();
    let mut color = [0.0; 3];
    for channel in &mut color {
        let value = values
            .next()
            .ok_or("Underwater fog $fogcolor needs three channels")?
            .parse::<f64>()
            .map_err(|_| "Underwater fog $fogcolor needs finite channels")?;
        if !value.is_finite() || !(0.0..=maximum).contains(&value) {
            return Err(format!(
                "Underwater fog $fogcolor channels must be finite within 0–{maximum}"
            ));
        }
        *channel = value as f32 * scale;
    }
    if values.next().is_some() {
        return Err("Underwater fog $fogcolor needs exactly three channels".into());
    }
    Ok(color)
}
