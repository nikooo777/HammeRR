use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::Arc;

use compiler::instances::{self, OccurrencePath, PreparedInstances, StaticPropPose};
use map_core::entity_helpers::Appearance;
use render::references::{self, Point};
use source_formats::entity_resources::ModelUse;
use source_formats::fgd::{Catalog, Class};
use source_formats::vmf::Entity;

use super::{AUXILIARY_BYTES, Owner, Presentation, Session, count_bytes};

mod images;

const SOURCE_BUDGET: usize = render::references::MAX_CPU_BYTES - AUXILIARY_BYTES;
const BUDGET_ERROR: &str = "Instance point helpers exceed the shared 64 MiB CPU budget";

struct Style {
    helper: Appearance,
    icon: Option<String>,
    sprite: bool,
    guide: bool,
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

fn style(name: &str, class: Option<&Class>) -> Arc<Style> {
    let class =
        class.filter(|_| !matches!(name, "light_spot" | "light_environment" | "light_dynamic"));
    let mut helper = class.map(Appearance::resolve).unwrap_or_default();
    helper.unsupported = Vec::new();
    let sprite = matches!(name, "env_sprite" | "env_sprite_oriented")
        || crate::sprite_resource::is_source(class);
    let icon = match class
        .filter(|_| {
            !helper.invalid_size && !sprite && !matches!(name, "move_rope" | "keyframe_rope")
        })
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
    let guide = class.is_some_and(|class| {
        class.helpers.iter().any(|helper| {
            matches!(helper.name.as_str(), "studio" | "studioprop") && !helper.arguments.is_empty()
        })
    });
    Arc::new(Style {
        helper,
        icon,
        sprite,
        guide,
    })
}

#[derive(Default)]
pub(super) struct Budget {
    pub vertices: usize,
    pub indices: usize,
    pub lines: usize,
    pub gpu_bytes: usize,
    pub models: usize,
    pub sprites: usize,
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
    pub(super) child: u32,
    pub(super) occurrence: Arc<OccurrencePath>,
    pub(super) poses: Vec<StaticPropPose>,
    pub(super) is_prop: bool,
    pub(super) model: bool,
    style: Arc<Style>,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = if self.style.sprite { "sprite" } else { "point" };
        write!(
            f,
            "Child {kind} {} · {}",
            self.child,
            self.occurrence.label()
        )
    }
}

impl Source {
    pub(super) fn helper_bounds(&self) -> Result<(glam::DVec3, glam::DVec3), String> {
        self.style
            .helper
            .world_bounds(&self.entity)
            .or_else(|| map_core::query::entity_bounds(&self.entity))
            .ok_or_else(|| format!("{self} has no finite bounds"))
    }

    fn icon_path(&self) -> Option<&str> {
        self.style
            .icon
            .as_deref()
            .filter(|_| self.entity.properties.get("model").is_none())
    }

    pub(super) fn has_marker(&self, session: &Session, view: render::ViewOptions) -> bool {
        view.entity_helpers
            || !self.style.helper.errors.is_empty()
            || self.style.sprite && self.sprite_marker(session, view)
            || self.style.guide && view.entity_model_guides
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

fn include_properties(bytes: usize, entity: &Entity) -> Result<usize, String> {
    let properties = &entity.properties.0;
    bytes
        .checked_add(properties.capacity() * size_of::<(String, String)>())
        .and_then(|bytes| {
            properties.iter().try_fold(bytes, |bytes, (key, value)| {
                bytes
                    .checked_add(key.capacity())?
                    .checked_add(value.capacity())
            })
        })
        .filter(|bytes| *bytes <= SOURCE_BUDGET)
        .ok_or_else(|| BUDGET_ERROR.to_owned())
}

pub(super) fn sources(
    prepared: &PreparedInstances<'_>,
    control: &compiler::Control,
    definitions: &Catalog,
    owners: &mut [Owner],
) -> Result<(Arc<[Source]>, Budget, usize), String> {
    let Some(stats) = prepared.stats() else {
        return Ok((Arc::default(), Budget::default(), 0));
    };
    let count = stats.point_lights
        + stats.spot_lights
        + stats.environment_lights
        + stats.spotlight_targets
        + stats.lighting_origins
        + stats.cubemaps
        + stats.fog_controllers
        + stats.player_spawns
        + stats.sprites
        + stats.static_props
        + stats.runtime_props
        + stats.runtime_entities;
    if count == 0 {
        return Ok((Arc::default(), Budget::default(), 0));
    }
    if count > instances::MAX_OBJECTS {
        return Err("Instance point helper count exceeds the object limit".into());
    }
    let mut budget = Budget::default();
    let mut styles = BTreeMap::new();
    let mut props = 0;
    let mut bytes = prepared
        .occurrence_bytes()
        .checked_add(count * (size_of::<Source>() + size_of::<Point<'_>>()))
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
        if !entity.solids.is_empty()
            || map_core::brush::is_detail(entity)
            || class.eq_ignore_ascii_case("info_overlay")
        {
            continue;
        }
        if entity.hidden || sources.len() == count {
            return Err("Prepared instance point entities do not match the expansion".into());
        }
        let occurrence = prepared
            .entity_occurrence(entity.id)
            .ok_or("Instance point occurrence is missing")?;
        let lower = class.to_ascii_lowercase();
        let usage = ModelUse::prop(&lower);
        let style = match styles.entry(lower) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let appearance = style(entry.key(), definitions.class(class));
                bytes = bytes.checked_add(appearance.bytes()).ok_or(BUDGET_ERROR)?;
                entry.insert(appearance)
            }
        };
        let poses = if matches!(usage, Some(ModelUse::Static)) {
            prepared
                .static_prop_poses(entity.id)
                .filter(|poses| {
                    !poses.is_empty() && poses.len() <= instances::MAX_EXPANSION_DEPTH + 1
                })
                .ok_or("Instance static prop poses are incomplete")?
                .to_vec()
        } else {
            Vec::new()
        };
        let prop = usage.is_some();
        let model = prop
            || (!style.sprite
                && entity
                    .properties
                    .get("model")
                    .is_some_and(|path| !path.trim().is_empty()));
        props += usize::from(prop);
        budget.sprites += usize::from(style.sprite);
        budget.models += usize::from(model);
        bytes = bytes
            .checked_add(poses.capacity() * size_of::<StaticPropPose>())
            .and_then(|bytes| {
                bytes
                    .checked_add(usize::from(style.sprite || style.guide) * images::MAX_ERROR_BYTES)
            })
            .ok_or(BUDGET_ERROR)?;
        let mut copy = Entity::new(entity.id, class);
        copy.properties = entity.properties.clone();
        bytes = include_properties(bytes, &copy)?;
        let source = Source {
            owner,
            entity: copy,
            child,
            occurrence: occurrence.clone(),
            style: style.clone(),
            poses,
            is_prop: prop,
            model,
        };
        let placement = owners
            .iter_mut()
            .find(|entry| entry.id == owner)
            .ok_or("Instance point owner is missing")?;
        if !prop {
            placement.point_helpers += 1;
        }
        if !model {
            let (low, high) = source.helper_bounds()?;
            placement.include([low, high]);
            let [vertices, indices, lines] = render::scene::point_helper_budget(entity);
            budget.vertices += vertices;
            budget.indices += indices;
            budget.lines += lines;
        }
        sources.push(source);
    }
    if sources.len() != count || props != stats.static_props + stats.runtime_props {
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

pub(super) fn brush_targets(
    prepared: &PreparedInstances<'_>,
    control: &compiler::Control,
    bytes: &mut usize,
) -> Result<Vec<(u32, Entity)>, String> {
    let mut targets = Vec::new();
    for entity in &prepared.vmf().entities {
        control.checkpoint()?;
        if entity.solids.is_empty() || entity.hidden {
            continue;
        }
        let Some(name) = entity
            .properties
            .get("targetname")
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let (Some(owner), Some(origin)) = (
            prepared.root_entity(entity.id),
            entity.properties.get("origin"),
        ) else {
            continue;
        };
        let mut target = Entity::new(entity.id, entity.classname().unwrap_or_default());
        target.properties.set("targetname", name);
        target.properties.set("origin", origin);
        *bytes = include_properties(*bytes, &target)?;
        super::reserve(&mut targets, 1, instances::MAX_OBJECTS)?;
        targets.push((owner, target));
    }
    *bytes = bytes
        .checked_add(targets.capacity() * (size_of::<(u32, Entity)>() + size_of::<&Entity>()))
        .filter(|bytes| *bytes <= SOURCE_BUDGET)
        .ok_or(BUDGET_ERROR)?;
    Ok(targets)
}

impl Presentation {
    pub(in crate::session) fn visible_brush_targets(&self) -> impl Iterator<Item = &Entity> {
        self.mesh
            .iter()
            .flat_map(|mesh| &mesh.brush_targets)
            .filter(|(owner, _)| self.owners.contains(owner))
            .map(|(_, entity)| entity)
    }

    pub(in crate::session) fn visible_points(&self) -> impl Iterator<Item = &Source> + Clone {
        self.points
            .iter()
            .filter(|source| self.owners.contains(&source.owner))
    }
}
