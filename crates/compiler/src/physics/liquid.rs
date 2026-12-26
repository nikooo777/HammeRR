use std::collections::{BTreeMap, BTreeSet};

use map_core::liquid::{self, Overrides};
use serde::{Deserialize, Serialize};
use source_formats::vmf::Vmf;

use crate::map::Map;
use crate::water::{LIQUID_CONTENTS, horizontal_surface};
use crate::{Control, PhysicsMode};

#[derive(Default)]
pub(crate) struct Controls {
    world: Overrides,
    solids: BTreeMap<u32, Overrides>,
}

impl Controls {
    pub(crate) fn prepare(
        map: &Map,
        vmf: &Vmf,
        physics: PhysicsMode,
        control: &Control,
    ) -> Result<Self, String> {
        let world = Overrides::read(&vmf.world.properties, &vmf.world.extra)
            .map_err(|error| format!("World {}: {error}", vmf.world.id))?;
        let mut solids = BTreeMap::new();
        for solid in vmf.world.solids.iter().filter(|s| !s.hidden) {
            control.checkpoint()?;
            let values = Overrides::from_solid(solid)?;
            if !values.is_empty() {
                solids.insert(solid.id, values);
            }
        }
        for entity in vmf.entities.iter().filter(|e| !e.hidden) {
            for solid in entity.solids.iter().filter(|s| !s.hidden) {
                control.checkpoint()?;
                if !Overrides::from_solid(solid)?.is_empty() {
                    return Err(format!(
                        "solid:{} belongs to entity:{}. Remove its pool overrides or move it to the world",
                        solid.id, entity.id
                    ));
                }
            }
        }
        let settings = Self { world, solids };
        if !settings.authored() {
            return Ok(settings);
        }
        if physics != PhysicsMode::Engine {
            return Err("Liquid current and damping require CS:S engine physics".into());
        }
        let mut pending: BTreeSet<_> = settings.solids.keys().copied().collect();
        let mut eligible = false;
        for brush in &map.brushes {
            control.checkpoint()?;
            let configured = pending.remove(&brush.id);
            if !configured && (settings.world.is_empty() || brush.contents & LIQUID_CONTENTS == 0) {
                continue;
            }
            if horizontal_surface(map, brush).is_none() {
                return Err(ineligible(brush.id));
            }
            eligible = true;
        }
        if let Some(&solid) = pending.first() {
            return Err(ineligible(solid));
        }
        if !eligible {
            return Err(
                "World liquid settings require retained structural world water or slime".into(),
            );
        }
        Ok(settings)
    }

    pub(crate) fn authored(&self) -> bool {
        !self.world.is_empty() || !self.solids.is_empty()
    }

    pub(crate) fn has_override(&self, solid: u32) -> bool {
        self.solids.contains_key(&solid)
    }

    pub(crate) fn flow(&self, solid: u32) -> Flow {
        let local = self.solids.get(&solid);
        Flow {
            current_hu: local
                .and_then(|v| v.current)
                .or(self.world.current)
                .unwrap_or([0.0; 3]),
            damping: local
                .and_then(|v| v.damping)
                .or(self.world.damping)
                .unwrap_or(liquid::DEFAULT_WATER_DAMPING),
        }
    }
}

pub(crate) fn ineligible(solid: u32) -> String {
    format!(
        "solid:{solid}: liquid settings require structural world water or slime with a visible horizontal top"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Flow {
    current_hu: [f32; 3],
    pub(super) damping: f32,
}

impl Flow {
    pub(crate) fn key(self) -> [u32; 4] {
        let [x, y, z] = self.current_hu.map(f32::to_bits);
        [x, y, z, self.damping.to_bits()]
    }

    pub(super) fn validate(self) -> Result<(), String> {
        liquid::validate_current(self.current_hu)?;
        liquid::validate_damping(self.damping)
    }

    pub(super) fn native_current(self) -> [f32; 3] {
        self.current_hu.map(|v| v * liquid::METERS_PER_HAMMER_UNIT)
    }
}
