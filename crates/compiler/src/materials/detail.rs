pub(super) const MAX_DETAIL_SCALAR_BYTES: usize = 32;
const CONTROLS: [&str; 3] = ["$detailscale", "$detailblendfactor", "$detailblendmode"];

pub(crate) fn is_parameter(key: &str) -> bool {
    key == "$detail" || CONTROLS.contains(&key)
}

pub(crate) fn validate_blend<'a>(
    get: impl Fn(&str) -> Option<&'a str>,
    max_mode: u32,
) -> Result<bool, String> {
    if get("$detail").is_none() {
        if CONTROLS.iter().any(|key| get(key).is_some()) {
            return Err("Detail controls require an explicit static $detail texture".into());
        }
        return Ok(false);
    }
    if let Some(value) = get("$detailblendfactor").map(str::trim_ascii)
        && (value.len() > MAX_DETAIL_SCALAR_BYTES
            || !value
                .parse::<f32>()
                .is_ok_and(|factor| (0.0..=1.0).contains(&factor)))
    {
        return Err("$detailblendfactor requires a finite scalar from zero to one".into());
    }
    if let Some(value) = get("$detailblendmode").map(str::trim_ascii)
        && (value.len() > MAX_DETAIL_SCALAR_BYTES
            || !value.parse::<u32>().is_ok_and(|mode| mode <= max_mode))
    {
        return Err(format!(
            "$detailblendmode requires an integer from 0 to {max_mode}"
        ));
    }
    Ok(true)
}
