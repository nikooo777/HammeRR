use std::collections::HashSet;

use source_formats::{
    bsp::PakLimits,
    gamefs::{GameFs, asset_relative},
    vmf::{Connection, Vmf},
};

use crate::{Control, Diagnostic, Report, asset_sources::BuildMaterialSources, map::MapEntity};

const MAX_TEXT_BYTES: usize = 254;
const DIRECTORY: &str = "scripts/vscripts/";

pub fn files(value: &str) -> Result<Vec<String>, String> {
    if value.len() > MAX_TEXT_BYTES {
        return Err(format!("vscripts exceeds {MAX_TEXT_BYTES} bytes"));
    }
    value
        .split(' ')
        .filter(|s| !s.is_empty())
        .map(file)
        .collect()
}

pub fn file(value: &str) -> Result<String, String> {
    let suffix = if value.contains('.') { "" } else { ".nut" };
    if DIRECTORY.len() + value.len() + suffix.len() > MAX_TEXT_BYTES {
        return Err(format!(
            "VScript path including {DIRECTORY} and .nut exceeds {MAX_TEXT_BYTES} bytes"
        ));
    }
    if value.is_empty()
        || value.trim() != value
        || value.contains(['"', '$', '*', '?'])
        || value.chars().any(char::is_control)
        || value
            .split(['/', '\\'])
            .any(|part| matches!(part, "" | "." | ".." | ".nut"))
        || suffix.is_empty() && !value.ends_with(".nut")
    {
        return Err(format!(
            "Expected a literal .nut filename relative to {DIRECTORY}, got {value:?}"
        ));
    }
    let relative = asset_relative(value).map_err(|e| format!("Invalid VScript path: {e}"))?;
    Ok(format!("{DIRECTORY}{relative}{suffix}"))
}

pub fn validate_source(path: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes[0] == 0 {
        return Err(format!("VScript {path} is empty"));
    }
    Ok(())
}

fn input(connection: &Connection) -> Option<Result<Vec<String>, String>> {
    let mut fields = connection.fields();
    if !fields.nth(1)?.eq_ignore_ascii_case("RunScriptFile") {
        return None;
    }
    Some(file(fields.next().unwrap_or_default()).map(|path| vec![path]))
}

pub(crate) fn capture(
    vmf: &Vmf,
    emitted: &[MapEntity],
    game: &GameFs,
    sources: &BuildMaterialSources,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    let limits = PakLimits::default();
    let mut remaining = limits.max_total_bytes;
    let mut seen = HashSet::new();
    let ids = emitted.iter().map(|e| e.id).collect::<HashSet<_>>();
    let world = ("world", vmf.world.id, &vmf.world.properties, &[][..]);
    let entities = vmf
        .entities
        .iter()
        .filter(|e| ids.contains(&e.id))
        .map(|e| {
            (
                "entity",
                e.id,
                &e.properties,
                e.connections.as_deref().unwrap_or_default(),
            )
        });
    for (kind, id, properties, outputs) in std::iter::once(world).chain(entities) {
        control.checkpoint()?;
        let scripts = properties.get_all("vscripts").map(files);
        let inputs = outputs.iter().filter_map(input);
        for declaration in scripts.chain(inputs) {
            let object = || Some(format!("{kind}:{id}"));
            let paths = match declaration {
                Ok(paths) => paths,
                Err(error) => {
                    report
                        .diagnostics
                        .push(Diagnostic::warning(error, object(), None));
                    continue;
                }
            };
            for path in paths {
                control.checkpoint()?;
                if !seen.insert(path.clone()) {
                    continue;
                }
                if seen.len() > limits.max_entries {
                    return Err(format!(
                        "VScript dependencies exceed {} files",
                        limits.max_entries
                    ));
                }
                let message = match sources.read_asset(
                    game,
                    &path,
                    remaining.min(limits.max_entry_bytes),
                ) {
                    Err(e) => {
                        let error = format!("Cannot read VScript {path}: {e}");
                        report
                            .diagnostics
                            .push(Diagnostic::error(&error, object(), None));
                        return Err(error);
                    }
                    Ok(Some(asset)) => {
                        remaining -= asset.bytes().len();
                        let Err(error) = validate_source(&path, asset.bytes()) else {
                            continue;
                        };
                        error
                    }
                    Ok(None) => format!(
                        "VScript {path} was not found. Make it available on the game's search path."
                    ),
                };
                report
                    .diagnostics
                    .push(Diagnostic::warning(message, object(), None));
            }
        }
    }
    Ok(())
}
