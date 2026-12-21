use std::collections::BTreeMap;
use std::sync::Arc;

use compiler::instances::{self, OccurrencePath, PreparedInstances};
use map_core::entity_helpers::Appearance;
use render::references::{self, Point};
use source_formats::vmf::Entity;

use super::{AUXILIARY_BYTES, Owner, Presentation, Session, count_bytes};

const SOURCE_BUDGET: usize = render::references::MAX_CPU_BYTES - AUXILIARY_BYTES;
const BUDGET_ERROR: &str = "Instance point helpers exceed the shared 64 MiB CPU budget";

pub(super) struct Style {
    helper: Appearance,
    icon: Option<String>,
}

impl Style {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + 2 * size_of::<usize>()
            + self.icon.as_ref().map_or(0, String::capacity)
            + self.helper.errors.capacity() * size_of::<String>()
            + self
                .helper
                .errors
                .iter()
                .map(String::capacity)
                .sum::<usize>()
    }
}

pub(super) type Styles = BTreeMap<&'static str, Arc<Style>>;

pub(super) fn styles(session: &Session) -> Styles {
    [
        "light",
        "light_spot",
        "light_environment",
        "info_target",
        "info_lighting",
        "env_cubemap",
        "env_fog_controller",
        "info_player_terrorist",
        "info_player_counterterrorist",
    ]
    .into_iter()
    .map(|name| {
        let class = session
            .definitions()
            .class(name)
            .filter(|_| !matches!(name, "light_spot" | "light_environment"));
        let mut helper = class.map(Appearance::resolve).unwrap_or_default();
        helper.unsupported = Vec::new();
        let icon = match class
            .filter(|_| !helper.invalid_size)
            .and_then(Session::reference_icon)
        {
            Some(Ok(path)) if path.len() <= 256 => Some(path.to_owned()),
            Some(Ok(_)) => {
                helper.errors.push("Icon path exceeds 256 bytes".into());
                None
            }
            Some(Err(error)) => {
                helper.errors.push(error.into());
                None
            }
            None => None,
        };
        (name, Arc::new(Style { helper, icon }))
    })
    .collect()
}

#[derive(Default)]
pub(super) struct Budget {
    pub vertices: usize,
    pub indices: usize,
    pub lines: usize,
    pub gpu_bytes: usize,
}

impl Budget {
    pub fn fits(&self, vertices: usize, indices: usize, lines: usize) -> bool {
        vertices + self.vertices <= references::MAX_VERTICES
            && indices + self.indices <= references::MAX_INDICES
            && lines + self.lines <= references::MAX_LINES
            && (indices + self.indices) / 3 <= references::MAX_TRIANGLES
    }
}

pub(in crate::session) struct Source {
    pub owner: u32,
    pub entity: Entity,
    child: u32,
    occurrence: Arc<OccurrencePath>,
    style: Arc<Style>,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Child point {} · {}",
            self.child,
            self.occurrence.label()
        )
    }
}

impl Source {
    fn icon_path(&self) -> Option<&str> {
        self.style
            .icon
            .as_deref()
            .filter(|_| self.entity.properties.get("model").is_none())
    }

    pub(super) fn has_marker(&self, session: &Session, view: render::ViewOptions) -> bool {
        view.entity_helpers
            || !self.style.helper.errors.is_empty()
            || self.icon_path().is_some_and(|path| {
                view.entity_images
                    || session
                        .materials
                        .icons
                        .cached(path)
                        .is_some_and(|asset| asset.report.error.is_some())
            })
    }

    pub(super) fn pick(&self, ray: &map_core::query::Ray) -> Option<f64> {
        if self.style.helper.local_bounds.is_some() {
            self.style
                .helper
                .pick(&self.entity, ray)
                .map(|hit| hit.distance)
        } else {
            map_core::query::ray_point_entity(ray, &self.entity)
        }
    }
}

pub(super) fn sources(
    prepared: &PreparedInstances<'_>,
    control: &compiler::Control,
    prop_bytes: usize,
    styles: &Styles,
    owners: &mut [Owner],
) -> Result<(Arc<[Source]>, Budget, usize), String> {
    let count = prepared.stats().map_or(0, |stats| {
        stats.point_lights
            + stats.spot_lights
            + stats.environment_lights
            + stats.spotlight_targets
            + stats.lighting_origins
            + stats.cubemaps
            + stats.fog_controllers
            + stats.player_spawns
    });
    if count == 0 {
        return Ok((Arc::default(), Budget::default(), prop_bytes));
    }
    if count > instances::MAX_OBJECTS {
        return Err("Instance point helper count exceeds the object limit".into());
    }
    let mut budget = Budget::default();
    // Retained props already account for the shared occurrence paths.
    let mut bytes = prop_bytes
        .max(prepared.occurrence_bytes())
        .checked_add(count * (size_of::<Source>() + size_of::<Point<'_>>()))
        .and_then(|bytes| bytes.checked_add(styles.values().map(|style| style.bytes()).sum()))
        .filter(|bytes| *bytes <= SOURCE_BUDGET)
        .ok_or(BUDGET_ERROR)?;
    let mut sources = Vec::new();
    sources
        .try_reserve_exact(count)
        .map_err(|error| error.to_string())?;
    for entity in &prepared.vmf().entities {
        control.checkpoint()?;
        let Some((owner, _, child)) = prepared.entity_origin(entity.id) else {
            continue;
        };
        let class = entity.classname().unwrap_or_default();
        let Some(style) = styles.get(class.to_ascii_lowercase().as_str()) else {
            continue;
        };
        if entity.hidden || !entity.solids.is_empty() || sources.len() == count {
            return Err("Prepared instance point helpers do not match the expansion".into());
        }
        let occurrence = prepared
            .entity_occurrence(entity.id)
            .ok_or("Instance point helper occurrence is missing")?;
        let (low, high) = style
            .helper
            .world_bounds(entity)
            .or_else(|| map_core::query::entity_bounds(entity))
            .ok_or("Instance point helper has no finite bounds")?;
        let placement = owners
            .iter_mut()
            .find(|entry| entry.id == owner)
            .ok_or("Instance point helper owner is missing")?;
        placement.include([low, high]);
        placement.point_helpers += 1;
        let [vertices, indices, lines] = render::scene::point_helper_budget(entity);
        budget.vertices += vertices;
        budget.indices += indices;
        budget.lines += lines;
        let mut copy = Entity::new(entity.id, class);
        copy.properties = entity.properties.clone();
        bytes = copy
            .properties
            .0
            .iter()
            .try_fold(
                bytes + copy.properties.0.capacity() * size_of::<(String, String)>(),
                |bytes, (key, value)| {
                    bytes
                        .checked_add(key.capacity())?
                        .checked_add(value.capacity())
                },
            )
            .filter(|bytes| *bytes <= SOURCE_BUDGET)
            .ok_or(BUDGET_ERROR)?;
        sources.push(Source {
            owner,
            entity: copy,
            child,
            occurrence: occurrence.clone(),
            style: style.clone(),
        });
    }
    if sources.len() != count {
        return Err("Prepared instance point helpers are missing".into());
    }
    budget.gpu_bytes =
        count_bytes(budget.vertices, budget.indices, budget.lines).ok_or(BUDGET_ERROR)?;
    if !budget.fits(0, 0, 0) || budget.gpu_bytes > references::MAX_GPU_BYTES {
        return Err("Instance point helpers exceed the shared geometry or GPU budget".into());
    }
    let bytes = bytes
        .checked_add(budget.gpu_bytes)
        .filter(|bytes| *bytes <= SOURCE_BUDGET)
        .ok_or(BUDGET_ERROR)?;
    Ok((sources.into(), budget, bytes))
}

impl Presentation {
    pub(in crate::session) fn visible_points(&self) -> impl Iterator<Item = &Source> + Clone {
        self.points
            .iter()
            .filter(|source| self.owners.contains(&source.owner))
    }

    pub(in crate::session) fn point_helpers<'a>(
        &'a self,
        session: &Session,
        mut slots: Option<usize>,
    ) -> Vec<Point<'a>> {
        let mut points = Vec::with_capacity(self.points.len());
        let mut assets = BTreeMap::new();
        for source in self.visible_points() {
            let path = source.icon_path();
            let icon_limited = path.is_some() && slots == Some(0);
            let icon = path.and_then(|path| {
                let library = &session.materials.icons;
                let asset = if let Some(remaining) = slots.as_mut().filter(|slots| **slots > 0) {
                    let asset = assets
                        .entry(path)
                        .or_insert_with(|| library.load(&session.game, path));
                    if asset.material.is_some() {
                        *remaining -= 1;
                    }
                    asset.clone()
                } else {
                    library
                        .cached(path)
                        .filter(|asset| asset.report.error.is_some())?
                };
                Some(Session::fgd_icon_instance(&source.entity, asset))
            });
            points.push(Point {
                owner: source.owner,
                source,
                icon_limited,
                entity: &source.entity,
                helper: &source.style.helper,
                icon,
            });
        }
        points
    }
}
