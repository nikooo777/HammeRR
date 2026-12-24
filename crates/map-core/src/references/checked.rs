use std::mem::size_of;

use source_formats::fgd::{Catalog, Class, Io, Property};
use source_formats::keyvalues::Node;
use source_formats::vmf::{Entity, Properties, Solid, VisGroup, Vmf};

use super::{Destination, Findable, Others, ScanWork, Work, properties_work, scan_visit};
use crate::Document;
use crate::metadata::{InputBudget, MAX_DEPTH, MAX_NODES};

const MAX_STORAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_SCAN_WORK: usize = 64 * 1024 * 1024;
const MAX_TARGETS: usize = 256;

pub(super) fn scan_checked(
    document: &Document,
    catalog: &Catalog,
) -> Result<Vec<super::Reference>, String> {
    let mut checkpoint = || Ok(());
    admit_snapshot_storage(document.vmf(), MAX_STORAGE_BYTES, &mut checkpoint)?;
    let captured = CollapseCatalog::capture(catalog)?;
    let mut work = ScanWork {
        remaining: MAX_SCAN_WORK,
        checkpoint: Some(&mut checkpoint),
    };
    let mut references = Vec::new();
    scan_visit(
        document,
        &Others::default(),
        &|name| catalog.class(name),
        (captured.name_bytes, captured.classes.len()),
        &mut work,
        &|_| true,
        &mut |reference, _| {
            references.push(reference.to_owned());
            Ok(false)
        },
    )?;
    Ok(references)
}

struct Admission<'a> {
    /// Without it only the memory counts.
    input: Option<InputBudget>,
    bytes: usize,
    items: usize,
    limit: usize,
    checkpoint: &'a mut dyn FnMut() -> Result<(), String>,
}

impl Admission<'_> {
    fn bytes(&mut self, bytes: usize) -> Result<(), String> {
        (self.checkpoint)()?;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|bytes| *bytes <= self.limit)
            .ok_or("Map snapshot exceeds its admitted storage limit")?;
        Ok(())
    }

    fn array<T>(&mut self, len: usize) -> Result<(), String> {
        self.items = self
            .items
            .checked_add(len)
            .filter(|items| self.input.is_none() || *items <= MAX_NODES)
            .ok_or("Map snapshot exceeds 131072 structural items")?;
        self.bytes(len.saturating_mul(size_of::<T>()))
    }

    fn text(&mut self, key: &str, value: &str) -> Result<(), String> {
        self.bytes(key.len().saturating_add(value.len()))?;
        let input = self.input.as_mut();
        let checked = input.map(|input| input.text(key, value));
        checked.unwrap_or(Ok(())).map_err(|error| error.to_string())
    }

    fn is_too_deep(&self, depth: usize) -> bool {
        self.input.is_some() && depth > MAX_DEPTH
    }

    fn properties(&mut self, properties: &Properties) -> Result<(), String> {
        self.array::<(String, String)>(properties.0.len())?;
        for (key, value) in &properties.0 {
            self.text(key, value)?;
        }
        Ok(())
    }

    fn optional_properties(&mut self, properties: Option<&Properties>) -> Result<(), String> {
        if let Some(properties) = properties {
            self.properties(properties)?;
        }
        Ok(())
    }

    fn nodes(&mut self, nodes: &[Node], depth: usize) -> Result<(), String> {
        if self.is_too_deep(depth) && !nodes.is_empty() {
            return Err("Metadata exceeds 64 levels".into());
        }
        self.array::<Node>(nodes.len())?;
        for node in nodes {
            self.text(&node.key, node.as_str().unwrap_or_default())?;
            if let Some(children) = node.children() {
                self.nodes(children, depth + 1)?;
            }
        }
        Ok(())
    }

    fn groups(&mut self, groups: &[VisGroup], depth: usize) -> Result<(), String> {
        if self.is_too_deep(depth) && !groups.is_empty() {
            return Err("Visgroups exceed 64 levels".into());
        }
        self.array::<VisGroup>(groups.len())?;
        for group in groups {
            self.text("", &group.name)?;
            self.properties(&group.extra_properties)?;
            self.nodes(&group.extra, 1)?;
            self.groups(&group.children, depth + 1)?;
        }
        Ok(())
    }

    fn rows<T>(&mut self, rows: Option<&[Vec<T>]>) -> Result<(), String> {
        if let Some(rows) = rows {
            self.array::<Vec<T>>(rows.len())?;
            for row in rows {
                self.bytes(row.len().saturating_mul(size_of::<T>()))?;
            }
        }
        Ok(())
    }

    fn solids(&mut self, solids: &[Solid]) -> Result<(), String> {
        self.array::<Solid>(solids.len())?;
        for solid in solids {
            self.optional_properties(solid.editor.as_ref())?;
            self.properties(&solid.extra_properties)?;
            self.nodes(&solid.extra, 1)?;
            self.array::<source_formats::vmf::Side>(solid.sides.len())?;
            for side in &solid.sides {
                self.text("", &side.material)?;
                self.properties(&side.extra_properties)?;
                self.nodes(&side.extra, 1)?;
                if let Some(displacement) = &side.displacement {
                    self.rows(displacement.normals.as_deref())?;
                    self.rows(displacement.distances.as_deref())?;
                    self.rows(displacement.offsets.as_deref())?;
                    self.rows(displacement.offset_normals.as_deref())?;
                    self.rows(displacement.alphas.as_deref())?;
                    self.rows(displacement.triangle_tags.as_deref())?;
                    if let Some(vertices) = &displacement.allowed_verts {
                        self.bytes(vertices.len().saturating_mul(size_of::<i32>()))?;
                    }
                    self.properties(&displacement.extra_properties)?;
                    self.nodes(&displacement.extra, 1)?;
                }
            }
        }
        Ok(())
    }
}

pub fn admit_collapse_snapshot(
    vmf: &Vmf,
    limit: usize,
    checkpoint: &mut dyn FnMut() -> Result<(), String>,
) -> Result<usize, String> {
    admit_snapshot_storage(vmf, limit, checkpoint)
}

pub fn admit_snapshot_storage(
    vmf: &Vmf,
    limit: usize,
    checkpoint: &mut dyn FnMut() -> Result<(), String>,
) -> Result<usize, String> {
    let mut budget = Admission {
        input: Some(InputBudget::default()),
        bytes: size_of::<Vmf>(),
        items: 0,
        limit: limit.min(MAX_STORAGE_BYTES),
        checkpoint,
    };
    count_snapshot(vmf, &mut budget)
}

/// Whether a copy of the map needs too much memory, however it is structured.
pub fn is_too_large_to_copy(vmf: &Vmf) -> bool {
    let mut budget = Admission {
        input: None,
        bytes: size_of::<Vmf>(),
        items: 0,
        limit: MAX_STORAGE_BYTES,
        checkpoint: &mut || Ok(()),
    };
    count_snapshot(vmf, &mut budget).is_err()
}

fn count_snapshot(vmf: &Vmf, budget: &mut Admission<'_>) -> Result<usize, String> {
    budget.bytes(0)?;
    budget.optional_properties(vmf.version_info.as_ref())?;
    budget.optional_properties(vmf.view_settings.as_ref())?;
    budget.groups(vmf.visgroups.as_deref().unwrap_or_default(), 1)?;
    budget.nodes(&vmf.visgroups_extra, 1)?;
    budget.nodes(&vmf.extra, 1)?;
    for node in vmf.cameras.iter().chain(vmf.cordon.iter()) {
        budget.nodes(std::slice::from_ref(node), 1)?;
    }
    budget.properties(&vmf.world.properties)?;
    budget.solids(&vmf.world.solids)?;
    budget.array::<source_formats::vmf::Group>(vmf.world.groups.len())?;
    for group in &vmf.world.groups {
        budget.optional_properties(group.editor.as_ref())?;
        budget.properties(&group.extra_properties)?;
        budget.nodes(&group.extra, 1)?;
    }
    budget.nodes(&vmf.world.extra, 1)?;
    budget.array::<Entity>(vmf.entities.len())?;
    for entity in &vmf.entities {
        budget.bytes(entity.layout_storage_bytes())?;
        budget.properties(&entity.properties)?;
        budget.optional_properties(entity.editor.as_ref())?;
        budget.nodes(&entity.extra, 1)?;
        let connections = entity.connections.as_deref().unwrap_or_default();
        budget.array::<source_formats::vmf::Connection>(connections.len())?;
        for connection in connections {
            budget.text(&connection.output, &connection.value)?;
        }
        budget.solids(&entity.solids)?;
    }
    Ok(budget.bytes)
}

pub struct CollapseCatalog {
    classes: Vec<Class>,
    name_bytes: usize,
}

impl CollapseCatalog {
    pub fn capture(catalog: &Catalog) -> Result<Self, String> {
        let mut checkpoint = || Ok(());
        let mut budget = Admission {
            input: Some(InputBudget::default()),
            bytes: 0,
            items: 0,
            limit: MAX_STORAGE_BYTES,
            checkpoint: &mut checkpoint,
        };
        let mut classes = Vec::new();
        let mut name_bytes = 0usize;
        for class in catalog.classes() {
            budget.array::<Class>(1)?;
            budget.text("", &class.name)?;
            budget.array::<Property>(class.properties.len())?;
            budget.array::<Io>(class.inputs.len())?;
            for property in &class.properties {
                budget.text(&property.name, &property.kind)?;
            }
            for input in &class.inputs {
                budget.text(&input.name, &input.kind)?;
            }
            name_bytes += class.name.len() + 1;
            classes.push(Class {
                name: class.name.clone(),
                kind: class.kind,
                description: String::new(),
                bases: Vec::new(),
                helpers: Vec::new(),
                outputs: Vec::new(),
                properties: class
                    .properties
                    .iter()
                    .map(|property| Property {
                        name: property.name.clone(),
                        kind: property.kind.clone(),
                        label: String::new(),
                        description: String::new(),
                        default: None,
                        choices: Vec::new(),
                        read_only: property.read_only,
                    })
                    .collect(),
                inputs: class
                    .inputs
                    .iter()
                    .map(|input| Io {
                        name: input.name.clone(),
                        kind: input.kind.clone(),
                        description: String::new(),
                    })
                    .collect(),
            });
        }
        Ok(Self {
            classes,
            name_bytes,
        })
    }
}

pub fn has_incoming_checked(
    document: &Document,
    catalog: &CollapseCatalog,
    targets: &[u32],
    checkpoint: &mut dyn FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    has_incoming_with_work(document, catalog, targets, MAX_SCAN_WORK, checkpoint)
}

fn has_incoming_with_work(
    document: &Document,
    catalog: &CollapseCatalog,
    targets: &[u32],
    limit: usize,
    checkpoint: &mut dyn FnMut() -> Result<(), String>,
) -> Result<bool, String> {
    admit_collapse_snapshot(document.vmf(), MAX_STORAGE_BYTES, checkpoint)?;
    if targets.len() > MAX_TARGETS {
        return Err("Reference inspection exceeds 256 targets".into());
    }
    let mut work = ScanWork {
        remaining: limit,
        checkpoint: Some(checkpoint),
    };
    let mut destinations = Vec::with_capacity(targets.len());
    for &id in targets {
        work.charge(document.vmf().entities.len())?;
        let entity = document.entity(id).ok_or("Entity no longer exists")?;
        work.charge(properties_work(entity, "targetname"))?;
        destinations.push(Destination::of(entity));
    }
    for entity in &document.vmf().entities {
        work.charge(properties_work(entity, "targetname"))?;
        work.charge(properties_work(entity, "classname"))?;
    }
    let findable = Findable::in_map(document);
    let mut lookups = Work::new();
    scan_visit(
        document,
        &Others::default(),
        &|name| {
            catalog
                .classes
                .iter()
                .find(|class| class.name.eq_ignore_ascii_case(name))
        },
        (catalog.name_bytes, catalog.classes.len()),
        &mut work,
        &|_| true,
        &mut |reference, work| {
            for destination in &destinations {
                work.charge(
                    destination
                        .name
                        .len()
                        .saturating_add(reference.target.len())
                        .saturating_add(1),
                )?;
                if reference.may_lead_to(destination, &findable, &mut lookups)? {
                    return Ok(true);
                }
            }
            Ok(false)
        },
    )
}
