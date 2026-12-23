use map_core::checks::{Location, Report, Severity};
use source_formats::vmf::Entity;

#[derive(Default)]
pub(super) struct Objectives {
    bomb_targets: usize,
    hostages: usize,
    rescue_zones: usize,
    first_hostage: Option<Location>,
    first_rescue: Option<Location>,
}

impl Objectives {
    pub(super) fn inspect(
        &mut self,
        entity: &Entity,
        location: &Location,
        report: &mut Report,
    ) -> bool {
        if entity.hidden {
            return false;
        }
        let class = entity.classname().unwrap_or_default();
        let (total, slots) = if class.eq_ignore_ascii_case("hostage_entity") {
            self.first_hostage.get_or_insert_with(|| location.clone());
            (&mut self.hostages, 12)
        } else {
            let buy = class.eq_ignore_ascii_case("func_buyzone");
            let bomb = class.eq_ignore_ascii_case("func_bomb_target");
            if !buy && !bomb && !class.eq_ignore_ascii_case("func_hostage_rescue") {
                return false;
            }
            if entity.solids.iter().all(|solid| solid.hidden) {
                report.add(
                    Severity::Warning,
                    "entity_geometry",
                    location,
                    format!("{class} needs a visible trigger brush. Check hidden brushes."),
                    None,
                );
                return true;
            }
            if buy {
                check_buy_team(entity, location, report);
                return false;
            }
            if bomb {
                (&mut self.bomb_targets, 2)
            } else {
                self.first_rescue.get_or_insert_with(|| location.clone());
                (&mut self.rescue_zones, 4)
            }
        };
        *total += 1;
        if *total == slots + 1 {
            report.add(Severity::Warning, "objective_slots", location,
                format!("CS:S sends only {slots} positions for {class}. Extra entities cannot each have a separate position on the radar."), None);
        }
        false
    }

    pub(super) fn finish(self, report: &mut Report) {
        let (location, missing) = match (self.first_hostage, self.first_rescue) {
            (Some(hostage), None) => (
                hostage,
                "a visible func_hostage_rescue with a trigger brush",
            ),
            (None, Some(zone)) => (zone, "a visible hostage_entity"),
            _ => return,
        };
        report.add(
            Severity::Warning,
            "hostage_setup",
            &location,
            format!("Hostage rescue needs {missing}. Check the visible map entities."),
            None,
        );
    }
}

fn check_buy_team(entity: &Entity, location: &Location, report: &mut Report) {
    let mut values = [None; 2];
    for (key, value) in ["TeamNum", "team"].into_iter().zip(&mut values) {
        let mut fields = entity.properties.get_all(key);
        let Some(field) = fields.next() else { continue };
        *value = field.trim().parse::<i32>().ok();
        if fields.next().is_some() || value.is_none() {
            report.add(
                Severity::Warning,
                "buy_zone_team",
                &Location {
                    property: Some(key.into()),
                    ..location.clone()
                },
                format!("Cannot determine the buy zone team. Use one integer for {key}."),
                None,
            );
            return;
        }
    }
    let message = match values {
        [selected, Some(legacy @ (1 | 2))] => {
            let effective = legacy + 1;
            if selected.is_none_or(|team| team == 0 || team == effective) {
                return;
            }
            format!("Legacy team {legacy} overrides TeamNum when the zone spawns. CS:S uses team {effective}.")
        }
        [Some(2 | 3), _] => return,
        _ => "Neither team can buy here at spawn. Set Team to Terrorist or Counter-Terrorist, or assign it at runtime.".into(),
    };
    report.add(
        Severity::Warning,
        "buy_zone_team",
        &Location {
            property: Some("TeamNum".into()),
            ..location.clone()
        },
        message,
        None,
    );
}
