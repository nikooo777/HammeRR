use source_formats::vmf::Connection;

use super::*;

fn builtin(class: &str, key: &str) -> bool {
    if matches!(key, "onuser1" | "onuser2" | "onuser3" | "onuser4") {
        return true;
    }
    match class {
        "func_breakable" | "func_breakable_surf" | "func_physbox" | "func_physbox_multiplayer" => {
            matches!(key, "onbreak" | "onhealthchanged")
        }
        "path_track" | "path_corner" => key == "onpass",
        "logic_relay" => matches!(key, "ontrigger" | "onspawn"),
        "logic_timer" => matches!(key, "ontimer" | "ontimerhigh" | "ontimerlow"),
        "logic_branch" => matches!(key, "ontrue" | "onfalse"),
        "logic_case" => {
            key == "ondefault"
                || key.strip_prefix("oncase").is_some_and(|number| {
                    number.len() == 2
                        && ("01"..="16").contains(&number)
                        && number.bytes().all(|b| b.is_ascii_digit())
                })
        }
        "math_counter" => matches!(key, "outvalue" | "onhitmin" | "onhitmax" | "ongetvalue"),
        "logic_auto" => matches!(
            key,
            "onmapspawn"
                | "onnewgame"
                | "onloadgame"
                | "onmaptransition"
                | "onbackgroundmap"
                | "onmultinewmap"
                | "onmultinewround"
        ),
        "func_button" | "func_rot_button" => matches!(
            key,
            "ondamaged" | "onpressed" | "onuselocked" | "onin" | "onout"
        ),
        "trigger_once" => matches!(key, "ontrigger" | "onstarttouch"),
        "trigger_multiple" => matches!(
            key,
            "ontrigger" | "onstarttouch" | "onstarttouchall" | "onendtouch" | "onendtouchall"
        ),
        "func_water_analog" | "func_movelinear" => matches!(key, "onfullyopen" | "onfullyclosed"),
        "func_door" | "func_door_rotating" => matches!(
            key,
            "onclose"
                | "onopen"
                | "onfullyopen"
                | "onfullyclosed"
                | "onblockedclosing"
                | "onblockedopening"
                | "onunblockedclosing"
                | "onunblockedopening"
                | "onlockeduse"
        ),
        _ => false,
    }
}

fn resembles_output(key: &str, value: &str) -> bool {
    if !key.starts_with("on") && !key.starts_with("out") {
        return false;
    }
    let mut fields = Connection::fields_in(value);
    let (Some(target), Some(input)) = (fields.next(), fields.next()) else {
        return false;
    };
    fields.nth(2).is_some()
        || (!target.trim().is_empty()
            && input.starts_with(|c: char| c.is_ascii_alphabetic())
            && !input.contains(char::is_whitespace))
}

pub(crate) fn normalize(
    vmf: &mut Cow<'_, Vmf>,
    definitions: Option<&Catalog>,
    work: &mut usize,
    control: &Control,
) -> Result<(), String> {
    let mut selected = Vec::new();
    for index in 0..vmf.entities.len() {
        control.checkpoint()?;
        let entity = &vmf.entities[index];
        if entity.hidden || !map_core::light::exists_in_game(entity) {
            continue;
        }
        let Some(class) = entity.classname() else {
            continue;
        };
        let class = class.to_ascii_lowercase();
        let definition = definitions.and_then(|catalog| catalog.class(&class));
        let outputs = definition.map_or(&[][..], |class| class.outputs.as_slice());
        selected.clear();
        for (i, (key, value)) in entity.properties.iter().enumerate() {
            names::charge(work, 1 + key.len() + outputs.len(), control)?;
            let trimmed = key.trim_end_matches(' ');
            let base = trimmed.split_once('#').map_or(trimmed, |(key, _)| key);
            let lower = base.to_ascii_lowercase();
            let declared = builtin(&class, &lower)
                || outputs
                    .iter()
                    .any(|output| output.name.eq_ignore_ascii_case(base));
            if !declared && !resembles_output(&lower, value) {
                continue;
            }
            if let Some(class) = definition {
                names::charge(work, class.properties.len(), control)?;
            }
            let property = definition.is_some_and(|class| class.property(key).is_some());
            if !declared {
                if !property {
                    return Err(format!(
                        "Entity {} has an undeclared output-like key {key:?}. Load its FGD or use Connections",
                        entity.id
                    ));
                }
                continue;
            }
            if base != key
                || runtime::link_field(&lower)
                || matches!(
                    lower.as_str(),
                    "classname" | "origin" | "angles" | "angle" | "model" | "hammerid"
                )
                || property
            {
                return Err(format!(
                    "Entity {} has an ambiguous output {key:?}. Use Connections with the exact output name",
                    entity.id
                ));
            }
            selected.push(i);
        }
        if selected.is_empty() {
            continue;
        }
        let entity = &mut vmf.to_mut().entities[index];
        let mut indices = selected.iter().copied().peekable();
        let mut position = 0;
        let scalars = entity.properties.0.extract_if(.., |_| {
            let take = indices.next_if_eq(&position).is_some();
            position += 1;
            take
        });
        // BSP lowering writes scalar keys first, then the connections block.
        let mut links = scalars
            .map(|(output, value)| Connection { output, value })
            .collect::<Vec<_>>();
        links.extend(entity.connections.take().into_iter().flatten());
        entity.connections = Some(links);
    }
    Ok(())
}
