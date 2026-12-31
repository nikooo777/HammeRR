use source_formats::vmf::outputs::{Key, classify};

use super::*;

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
            let kind = classify(&class, definition, key, value);
            if kind != Key::Property
                && let Some(class) = definition
            {
                names::charge(work, class.properties.len(), control)?;
            }
            if kind.checked_output(entity.id, key)? {
                selected.push(i);
            }
        }
        if !selected.is_empty() {
            vmf.to_mut().entities[index].group_outputs(&selected);
        }
    }
    Ok(())
}
