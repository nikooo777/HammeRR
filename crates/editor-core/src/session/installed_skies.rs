use std::collections::BTreeSet;

use compiler::sky_assets::SUFFIXES;

use super::Session;
use crate::inspector::{Choice, Control, Field};

const HDR_ENDING: &str = "_hdr";

#[derive(Default)]
pub(super) struct InstalledSkies {
    epoch: Option<u64>,
    names: BTreeSet<String>,
}

fn complete_skies(materials: Vec<String>) -> BTreeSet<String> {
    let faces = materials
        .iter()
        .filter_map(|path| {
            path.strip_prefix("materials/skybox/")?
                .strip_suffix(".vmt")
                .map(str::to_owned)
        })
        .collect::<BTreeSet<_>>();
    faces
        .iter()
        .filter_map(|face| face.strip_suffix(SUFFIXES[0]))
        .filter(|name| {
            SUFFIXES
                .iter()
                .all(|suffix| faces.contains(&format!("{name}{suffix}")))
        })
        .map(str::to_owned)
        .collect()
}

fn hdr_version_of_another(name: &str, skies: &BTreeSet<String>) -> bool {
    name.strip_suffix(HDR_ENDING)
        .is_some_and(|base| skies.contains(base))
}

impl Session {
    fn installed_skies(&self) -> BTreeSet<String> {
        let mut skies = self.installed_skies.borrow_mut();
        if skies.epoch != Some(self.content_epoch) {
            skies.names = self
                .game
                .list("materials/skybox", ".vmt")
                .map(complete_skies)
                .unwrap_or_default();
            skies.epoch = Some(self.content_epoch);
        }
        skies.names.clone()
    }

    pub(super) fn offer_installed_skies(&self, field: &mut Field) {
        let skies = self.installed_skies();
        if skies.is_empty() {
            return;
        }
        field.control = Control::Choices;
        field.choices = skies
            .iter()
            .filter(|name| {
                name.eq_ignore_ascii_case(&field.value) || !hdr_version_of_another(name, &skies)
            })
            .map(|name| Choice {
                value: if name.eq_ignore_ascii_case(&field.value) {
                    field.value.clone()
                } else {
                    name.clone()
                },
                label: name.clone(),
            })
            .collect();
        if !field
            .choices
            .iter()
            .any(|choice| choice.value == field.value)
        {
            field.choices.insert(
                0,
                Choice {
                    label: if field.value.is_empty() {
                        "None".into()
                    } else {
                        format!("{} (not installed)", field.value)
                    },
                    value: field.value.clone(),
                },
            );
        }
    }
}
