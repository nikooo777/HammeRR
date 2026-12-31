use crate::fgd::Class;

use super::Connection;

pub fn link_field(key: &str) -> bool {
    matches!(
        key,
        "targetname"
            | "target"
            | "parentname"
            | "parentattachment"
            | "killtarget"
            | "lightingorigin"
            | "damagefilter"
            | "filtername"
            | "vscripts"
            | "thinkfunction"
            | "globalname"
    )
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Property,
    DeclaredProperty,
    Output,
    Ambiguous,
    Undeclared,
}

impl Key {
    pub fn checked_output(self, id: u32, key: &str) -> Result<bool, String> {
        match self {
            Self::Property | Self::DeclaredProperty => Ok(false),
            Self::Output => Ok(true),
            Self::Undeclared => Err(format!(
                "Entity {id} has an undeclared output-like key {key:?}. Load its FGD or use Connections"
            )),
            Self::Ambiguous => Err(format!(
                "Entity {id} has an ambiguous output {key:?}. Use Connections with the exact output name"
            )),
        }
    }
}

pub fn classify(class: &str, definition: Option<&Class>, key: &str, value: &str) -> Key {
    let trimmed = key.trim_end_matches(' ');
    let base = trimmed.split_once('#').map_or(trimmed, |(key, _)| key);
    let lower = base.to_ascii_lowercase();
    let declared = builtin(class, &lower)
        || definition.is_some_and(|class| {
            class
                .outputs
                .iter()
                .any(|output| output.name.eq_ignore_ascii_case(base))
        });
    if !declared && !resembles_output(&lower, value) {
        return Key::Property;
    }
    let property = definition.is_some_and(|class| class.property(key).is_some());
    if !declared {
        return if property {
            Key::DeclaredProperty
        } else {
            Key::Undeclared
        };
    }
    if base != key
        || link_field(&lower)
        || matches!(
            lower.as_str(),
            "classname" | "origin" | "angles" | "angle" | "model" | "hammerid"
        )
        || property
    {
        return Key::Ambiguous;
    }
    Key::Output
}

#[derive(Clone, Debug)]
pub(super) struct ScalarLayout {
    classname: String,
    pub(super) block: bool,
    fields: Vec<(usize, String)>,
}

impl ScalarLayout {
    pub(super) fn len(&self) -> usize {
        self.fields.len()
    }

    pub(super) fn storage_bytes(&self) -> usize {
        std::mem::size_of_val(self)
            + self.classname.len()
            + std::mem::size_of_val(self.fields.as_slice())
            + self
                .fields
                .iter()
                .map(|(_, name)| name.len())
                .sum::<usize>()
    }
}

impl super::Entity {
    pub fn edit_connections(&mut self) -> &mut Vec<Connection> {
        self.layout.scalar_outputs = None;
        self.connections.get_or_insert_default()
    }

    pub(super) fn scalar_layout(&self) -> Option<&ScalarLayout> {
        let layout = self.layout.scalar_outputs.as_deref()?;
        let connections = self.connections.as_deref()?;
        if self.classname()? != layout.classname
            || (connections.len() != layout.len() && !layout.block)
            || !connections
                .get(..layout.len())?
                .iter()
                .zip(&layout.fields)
                .all(|(link, (_, key))| link.output == *key)
        {
            return None;
        }
        Some(layout)
    }

    pub(super) fn source_properties<'a>(
        &'a self,
        layout: Option<&'a ScalarLayout>,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        let mut properties = self.properties.iter().peekable();
        let mut fields = layout
            .into_iter()
            .flat_map(|layout| &layout.fields)
            .peekable();
        let mut connections = self.connections.iter().flatten();
        let count = self.properties.0.len() + layout.map_or(0, ScalarLayout::len);
        (0..count).map(move |index| {
            if fields
                .next_if(|(position, _)| *position <= index || properties.peek().is_none())
                .is_some()
            {
                let link = connections.next().expect("matched scalar output");
                (link.output.as_str(), link.value.as_str())
            } else {
                properties.next().expect("matched scalar property")
            }
        })
    }

    pub fn bind_outputs(&mut self, catalog: &crate::fgd::Catalog) -> bool {
        let Some(class) = self.classname().map(str::to_ascii_lowercase) else {
            return false;
        };
        let definition = catalog.class(&class);
        let layout = self.scalar_layout();
        let selected = self
            .source_properties(layout)
            .enumerate()
            .filter_map(|(i, (key, value))| {
                (classify(&class, definition, key, value) == Key::Output).then_some(i)
            })
            .collect::<Vec<_>>();
        if let Some(layout) = layout {
            if selected
                .iter()
                .copied()
                .eq(layout.fields.iter().map(|&(index, _)| index))
            {
                return false;
            }
            let count = layout.len();
            let block = layout.block;
            let fields = self
                .source_properties(Some(layout))
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            self.properties.0 = fields;
            if let Some(connections) = &mut self.connections {
                connections.drain(..count);
                if !block {
                    self.connections = None;
                }
            }
        } else if selected.is_empty() {
            self.layout.scalar_outputs = None;
            return false;
        }
        self.layout.scalar_outputs = None;
        if !selected.is_empty() {
            self.group_outputs(&selected);
        }
        true
    }

    // BSP entity keys precede the connections block, even if it occurs first in the VMF.
    pub fn group_outputs(&mut self, selected: &[usize]) {
        let mut indices = selected.iter().copied().peekable();
        let mut position = 0;
        let mut fields = Vec::new();
        let block = self.connections.is_some();
        let scalars = self.properties.0.extract_if(.., |(key, _)| {
            let take = indices.next_if_eq(&position).is_some();
            if take {
                fields.push((position, key.clone()));
            }
            position += 1;
            take
        });
        let mut links = scalars
            .map(|(output, value)| Connection { output, value })
            .collect::<Vec<_>>();
        links.extend(self.connections.take().into_iter().flatten());
        self.connections = Some(links);
        if !fields.is_empty()
            && let Some(classname) = self.classname()
        {
            self.layout.scalar_outputs = Some(Box::new(ScalarLayout {
                classname: classname.into(),
                block,
                fields,
            }));
        }
    }
}
