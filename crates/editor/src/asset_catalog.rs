use serde_json::Value;
use slint::{Model, ModelRc, SharedString, VecModel};

use crate::AssetGroup;

pub const PAGE_SIZE: usize = 60;
pub const ALL: &str = "all";

fn section(id: &str) -> &'static str {
    match id.split_once(':').map(|(kind, _)| kind) {
        Some("category") => "KINDS",
        Some("folder") => "FOLDERS",
        Some("script") => "SCRIPT FILES",
        Some("file") => "FILES",
        _ => "",
    }
}

pub fn group_rows<'a>(
    groups: impl IntoIterator<Item = (&'a str, &'a str, usize)>,
) -> ModelRc<AssetGroup> {
    let mut previous = "";
    let rows = groups
        .into_iter()
        .map(|(id, label, count)| {
            let heading = section(id);
            let starts_section = heading != previous;
            previous = heading;
            AssetGroup {
                id: id.into(),
                label: match label.strip_prefix("Folder · ").unwrap_or(label) {
                    "" => "Top folder",
                    label => label,
                }
                .into(),
                heading: if starts_section { heading } else { "" }.into(),
                count: count.to_string().into(),
            }
        })
        .collect::<Vec<_>>();
    ModelRc::new(VecModel::from(rows))
}

fn report_groups(report: &Value) -> impl Iterator<Item = (&str, &str, usize)> {
    report["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            (
                row["id"].as_str().unwrap_or_default(),
                row["label"].as_str().unwrap_or_default(),
                row["count"].as_u64().unwrap_or_default() as usize,
            )
        })
}

pub fn report_group_rows(report: &Value) -> ModelRc<AssetGroup> {
    group_rows(report_groups(report))
}

pub fn has_group(report: &Value, group: &str) -> bool {
    report_groups(report).any(|(id, _, _)| id == group)
}

pub fn total(report: &Value) -> usize {
    report["total"].as_u64().unwrap_or_default() as usize
}

pub fn count_label(total: usize, singular: &str, plural: &str) -> SharedString {
    format!("{total} {}", if total == 1 { singular } else { plural }).into()
}

pub fn extend_rows<T: Clone + 'static>(
    current: ModelRc<T>,
    start: usize,
    added: Vec<T>,
) -> ModelRc<T> {
    if start > 0
        && current.row_count() == start
        && let Some(rows) = current.as_any().downcast_ref::<VecModel<T>>()
    {
        rows.extend(added);
        return current;
    }
    ModelRc::new(VecModel::from(added))
}
