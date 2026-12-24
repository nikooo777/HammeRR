use serde_json::Value;
use slint::{ComponentHandle, Model};

use super::{Actor, CompileWindow, DocumentAccess};
use crate::{BuildDiagnosticGroupRow, BuildDiagnosticRow};

fn position_text(position: &Value) -> String {
    match position.as_array() {
        Some(axes) => axes
            .iter()
            .filter_map(Value::as_f64)
            .map(|axis| ((axis * 100.0).round() / 100.0).to_string())
            .collect::<Vec<_>>()
            .join(" "),
        None => position.to_string(),
    }
}

pub(super) fn bind(window: &CompileWindow, access: &DocumentAccess) {
    let (callback_window, target) = (window.as_weak(), access.downgrade());
    window.on_frame_diagnostic(move |token, index| {
        let Some(window) = callback_window.upgrade() else {
            return;
        };
        let result = usize::try_from(index)
            .map_err(|_| "Diagnostic index is unavailable".to_owned())
            .and_then(|index| {
                target.upgrade()?.with_session(|session| {
                    session.frame_build_diagnostic(
                        Actor::User,
                        token.as_str(),
                        index,
                        window.get_aspect(),
                    )
                })
            });
        let failed = result.is_err();
        let message = match result {
            Ok(shown) if shown["may_be_hidden"] == true => {
                "The view points at it, but a surface or fog may hide it.".to_owned()
            }
            Ok(_) => "The view shows it now.".to_owned(),
            Err(error) => format!("Cannot show it: {error}"),
        };
        let rows = window.get_diagnostic_rows();
        if let Some((slot, mut row)) = rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.job_token.as_str() == token.as_str() && row.index == index)
        {
            row.feedback = message.into();
            row.feedback_failed = failed;
            rows.set_row_data(slot, row);
        } else {
            window.set_message(message.into());
        }
    });
}

const TECHNICAL_NOTES: &str = "Technical notes";

const NO_PROBLEMS: &str = "No problems found.";

fn level_counts<'a>(diagnostics: impl Iterator<Item = &'a Value>, succeeded: bool) -> String {
    let (mut errors, mut warnings, mut notes) = (0, 0, 0);
    for diagnostic in diagnostics {
        match diagnostic["level"].as_str() {
            Some("error") => errors += 1,
            Some("warning") => warnings += 1,
            _ => notes += 1,
        }
    }
    if succeeded && errors + warnings == 0 {
        return NO_PROBLEMS.to_owned();
    }
    [
        (errors, "error", "errors"),
        (warnings, "warning", "warnings"),
        (notes, "note", "notes"),
    ]
    .into_iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| crate::count::count(count, one, many))
    .collect::<Vec<_>>()
    .join(" · ")
}

pub(super) fn refresh(window: &CompileWindow, job: &Value) {
    let result = &job["result"];
    let token = job["token"].as_str().unwrap_or_default();
    let previous = window.get_diagnostic_rows();
    let diagnostics = result["diagnostics"].as_array();
    let mut messages = Vec::new();
    let error = result["error"].as_str().unwrap_or_default();
    if !error.is_empty() {
        messages.push(error.to_owned());
    }
    let rows = diagnostics
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(slot, diagnostic)| {
            let index = diagnostic["index"]
                .as_u64()
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1);
            let heading = format!(
                "{}{}",
                diagnostic["level"].as_str().unwrap_or("info"),
                diagnostic["object"]
                    .as_str()
                    .map(|object| format!(" · {object}"))
                    .unwrap_or_default()
            );
            let message = diagnostic["message"].as_str().unwrap_or_default();
            messages.push(format!("{heading}: {message}"));
            let world = diagnostic["position_space"] == "world";
            let available =
                diagnostic["frame_available"] == true && world && index >= 0 && !token.is_empty();
            let reason = if available {
                ""
            } else {
                diagnostic["frame_unavailable_reason"].as_str().unwrap_or(
                    if token.is_empty() || index < 0 {
                        "No retained diagnostic identity is available"
                    } else {
                        "No certified captured world position is available"
                    },
                )
            };
            let kept = previous
                .row_data(slot)
                .filter(|row| row.job_token.as_str() == token && row.index == index);
            BuildDiagnosticRow {
                job_token: token.into(),
                index,
                heading: heading.into(),
                message: message.into(),
                position: if diagnostic["position"].is_null() {
                    "".into()
                } else {
                    format!(
                        "{}: {}",
                        if world { "World position" } else { "Position" },
                        position_text(&diagnostic["position"])
                    )
                    .into()
                },
                frame_available: available,
                unavailable_reason: reason.into(),
                feedback: kept
                    .as_ref()
                    .map(|row| row.feedback.clone())
                    .unwrap_or_default(),
                feedback_failed: kept.is_some_and(|row| row.feedback_failed),
            }
        })
        .collect::<Vec<_>>();
    let count = result["diagnostic_count"].as_u64().unwrap_or_default();
    let summary = if result.is_null() {
        "Problems appear here when the build finishes.".to_owned()
    } else if count > rows.len() as u64 {
        format!("Showing the first {} of {count} messages.", rows.len())
    } else {
        level_counts(diagnostics.into_iter().flatten(), result["success"] == true)
    };
    if count > rows.len() as u64 || messages.is_empty() {
        messages.push(summary.clone());
    }
    window.set_diagnostic_summary(summary.into());
    window.set_diagnostic_error(error.into());
    if !previous.iter().eq(rows.iter().cloned()) {
        window.set_diagnostic_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
    }
    let severity = |group: &BuildDiagnosticGroupRow| {
        let level = group
            .indices
            .row_data(0)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| result["diagnostics"][index]["level"].as_str());
        match level {
            Some("error") => 0,
            Some("warning") => 1,
            _ => 2,
        }
    };
    let mut groups = result["diagnostic_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|group| {
            let indices = group["indices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|index| index.as_u64().and_then(|index| i32::try_from(index).ok()))
                .collect::<Vec<_>>();
            BuildDiagnosticGroupRow {
                title: group["title"].as_str().unwrap_or_default().into(),
                indices: slint::ModelRc::new(slint::VecModel::from(indices)),
                expanded: false,
                notes: false,
            }
        })
        .collect::<Vec<_>>();
    groups.sort_by_key(severity);
    let first_note = groups.partition_point(|group| severity(group) < 2);
    let notes = groups
        .split_off(first_note)
        .iter()
        .flat_map(|group| group.indices.iter())
        .collect::<Vec<_>>();
    if !notes.is_empty() {
        groups.push(BuildDiagnosticGroupRow {
            title: TECHNICAL_NOTES.into(),
            indices: slint::ModelRc::new(slint::VecModel::from(notes)),
            expanded: false,
            notes: true,
        });
    }
    let previous_groups = window.get_diagnostic_groups();
    if previous_groups.row_count() != groups.len()
        || !previous_groups.iter().zip(&groups).all(|(before, after)| {
            before.title == after.title && before.indices.iter().eq(after.indices.iter())
        })
    {
        window.set_diagnostic_groups(slint::ModelRc::new(slint::VecModel::from(groups)));
    }
    window.set_diagnostics(messages.join("\n\n").into());
}
