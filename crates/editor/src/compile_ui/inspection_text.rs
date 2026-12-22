use serde_json::Value;

pub(super) fn build_note(build: &Value) -> String {
    let note = match build["status"].as_str() {
        Some("current") => "",
        Some("stale") => "The map changed after this build. Compile again to update.",
        _ => "Compile the map first.",
    };
    if build["render_context"]["pending_preview"] == true {
        return format!("{note} The previewed changes are not in this build.")
            .trim_start()
            .into();
    }
    note.into()
}

pub(super) fn page_range(offset: usize, returned: usize, total: Option<usize>) -> String {
    match total {
        None | Some(0) => String::new(),
        Some(total) if returned == total => crate::count::count(total, "row", "rows"),
        Some(total) => format!("{}–{} of {total}", offset + 1, offset + returned),
    }
}

pub(super) fn channel_name(value: &Value) -> String {
    value.as_str().unwrap_or("?").to_uppercase()
}

pub(super) fn position(value: &Value) -> String {
    value
        .as_array()
        .map(|axes| {
            axes.iter()
                .map(|axis| {
                    ((axis.as_f64().unwrap_or_default() * 100.0).round() / 100.0).to_string()
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}
