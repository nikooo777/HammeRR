use glam::DVec3;
use source_formats::{
    keyvalues::{Node, Value},
    vmf::{Vmf, format_vec3, parse_vec3},
};

pub const MAX_GENERATED_TERRAIN_PATCHES: usize = 512;
use crate::{EditError, Plane, Transaction, clip};

mod scope;
pub(crate) use scope::outside;
pub use scope::{MAX_ACTIVE, Scope};

pub const SHELL_THICKNESS: f64 = 16.0;
pub const MIN_EXTENT: f64 = 16.0;
pub const MAX_COORDINATE: f64 = crate::checks::SOURCE_COORDINATE_LIMIT - SHELL_THICKNESS;

pub fn trim_world_brush(
    tx: &mut Transaction,
    id: u32,
    planes: impl IntoIterator<Item = Plane>,
    material: &str,
) -> Result<(), EditError> {
    let source = tx
        .document()
        .solid(id)
        .ok_or_else(|| invalid(format!("Missing world brush {id}")))?;
    if source.sides.iter().any(|side| side.displacement.is_some()) {
        return Err(invalid("Region brush trimming cannot cut terrain"));
    }
    let mut planes = planes.into_iter().peekable();
    if material.trim().is_empty() || planes.peek().is_none() {
        return Err(invalid(
            "Region trimming needs cut planes and a cap material",
        ));
    }
    let mut trimmed = source.clone();
    for plane in planes {
        trimmed = clip::half(&trimmed, clip::normalized_plane(plane)?, material)?;
        trimmed.sides.last_mut().unwrap().id = tx.new_side_id()?;
    }
    *tx.solid_mut(id)? = trimmed;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub mins: DVec3,
    pub maxs: DVec3,
}

impl Bounds {
    pub fn validate(self) -> Result<Self, EditError> {
        if !self.mins.is_finite()
            || !self.maxs.is_finite()
            || self.mins.abs().max_element() > MAX_COORDINATE
            || self.maxs.abs().max_element() > MAX_COORDINATE
            || (self.maxs - self.mins).min_element() < MIN_EXTENT
        {
            return Err(invalid(format!(
                "bounds must be finite, within ±{MAX_COORDINATE}, and at least {MIN_EXTENT} units wide on every axis"
            )));
        }
        Ok(self)
    }

    pub fn interior_planes(self, domain: Bounds) -> impl Iterator<Item = Plane> {
        self.planes()
            .into_iter()
            .zip(domain.planes())
            .filter_map(|(plane, outer)| (plane != outer).then_some(plane))
    }

    pub fn contains(self, point: DVec3) -> bool {
        point.is_finite() && point.cmpge(self.mins).all() && point.cmple(self.maxs).all()
    }

    pub fn intersects(self, mins: DVec3, maxs: DVec3) -> bool {
        mins.cmple(self.maxs).all() && maxs.cmpge(self.mins).all()
    }

    pub fn planes(self) -> [Plane; 6] {
        [
            (DVec3::NEG_X, -self.mins.x),
            (DVec3::X, self.maxs.x),
            (DVec3::NEG_Y, -self.mins.y),
            (DVec3::Y, self.maxs.y),
            (DVec3::NEG_Z, -self.mins.z),
            (DVec3::Z, self.maxs.z),
        ]
        .map(|(normal, dist)| Plane { normal, dist })
    }

    pub fn shell(self) -> [(DVec3, DVec3); 6] {
        std::array::from_fn(|index| {
            let axis = index / 2;
            let upper = index % 2 == 1;
            let mut mins = self.mins - DVec3::splat(SHELL_THICKNESS);
            let mut maxs = self.maxs + DVec3::splat(SHELL_THICKNESS);
            for previous in 0..axis {
                mins[previous] = self.mins[previous];
                maxs[previous] = self.maxs[previous];
            }
            if upper {
                mins[axis] = self.maxs[axis];
            } else {
                maxs[axis] = self.mins[axis];
            }
            (mins, maxs)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Definition {
    pub enabled: bool,
    pub bounds: Bounds,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Configuration {
    pub enabled: bool,
    pub boxes: Vec<Bounds>,
}

impl Configuration {
    pub fn envelope(&self) -> Option<Bounds> {
        scope::envelope(&self.boxes)
    }
}

impl From<Scope> for Configuration {
    fn from(scope: Scope) -> Self {
        Self {
            enabled: true,
            boxes: scope.boxes().to_vec(),
        }
    }
}

fn invalid(message: impl std::fmt::Display) -> EditError {
    EditError::Invalid(format!("Imported cordon / compile region: {message}"))
}

fn is_region(node: &Node) -> bool {
    node.key.eq_ignore_ascii_case("cordon") || node.key.eq_ignore_ascii_case("cordons")
}

fn roots(vmf: &Vmf) -> impl Iterator<Item = &Node> {
    vmf.cordon
        .iter()
        .chain(&vmf.extra)
        .filter(|node| is_region(node))
}

fn children(node: &Node) -> Result<&[Node], EditError> {
    node.children()
        .ok_or_else(|| invalid("metadata must be a block"))
}

fn unique<'a>(nodes: &'a [Node], key: &str) -> Result<Option<&'a Node>, EditError> {
    let mut values = nodes
        .iter()
        .filter(|node| node.key.eq_ignore_ascii_case(key));
    let result = values.next();
    if values.next().is_some() {
        return Err(invalid(format!("repeated {key} fields")));
    }
    Ok(result)
}

fn enabled(nodes: &[Node]) -> Result<bool, EditError> {
    match unique(nodes, "active")? {
        None => Ok(false),
        Some(node) => match node.as_str().map(str::trim) {
            Some(value) if value == "0" || value.eq_ignore_ascii_case("false") => Ok(false),
            Some(value) if value == "1" || value.eq_ignore_ascii_case("true") => Ok(true),
            _ => Err(invalid("invalid active flag; use 0/1 or false/true")),
        },
    }
}

fn vector(nodes: &[Node], key: &str) -> Result<DVec3, EditError> {
    let text = unique(nodes, key)?
        .and_then(Node::as_str)
        .ok_or_else(|| invalid(format!("one {key} vector is required")))?;
    let text = text.trim();
    let text = match (text.strip_prefix('('), text.strip_suffix(')')) {
        (Some(_), Some(_)) => &text[1..text.len() - 1],
        (None, None) => text,
        _ => return Err(invalid(format!("invalid {key} vector"))),
    };
    parse_vec3(text).ok_or_else(|| invalid(format!("invalid {key} vector")))
}

fn bounds(nodes: &[Node]) -> Result<Bounds, EditError> {
    Bounds {
        mins: vector(nodes, "mins")?,
        maxs: vector(nodes, "maxs")?,
    }
    .validate()
}

fn box_bounds(nodes: &[Node]) -> Result<Bounds, EditError> {
    let shape = unique(nodes, "box")?.ok_or_else(|| invalid("one box block is required"))?;
    bounds(children(shape)?)
}

fn is_entry(node: &Node) -> bool {
    node.key.eq_ignore_ascii_case("cordon")
}

pub fn active(vmf: &Vmf) -> Result<Option<Scope>, EditError> {
    active_roots(roots(vmf))
}

fn active_roots<'a>(nodes: impl Iterator<Item = &'a Node>) -> Result<Option<Scope>, EditError> {
    let mut boxes = Vec::new();
    for node in nodes {
        let fields = children(node)?;
        if !enabled(fields)? {
            continue;
        }
        if !boxes.is_empty() {
            return Err(invalid("multiple active root regions are unsupported"));
        }
        if is_entry(node) {
            boxes.push(bounds(fields)?);
            continue;
        }
        for entry in fields.iter().filter(|child| is_entry(child)) {
            let data = children(entry)?;
            if enabled(data)? {
                if boxes.len() == MAX_ACTIVE {
                    return Err(invalid(format!(
                        "select at most {MAX_ACTIVE} saved regions for builds"
                    )));
                }
                boxes.push(box_bounds(data)?);
            }
        }
        if boxes.is_empty() {
            return Err(invalid("active metadata has no enabled region"));
        }
    }
    if boxes.is_empty() {
        return Ok(None);
    }
    Scope::new(boxes).map(Some)
}

pub const MAX_SAVED: usize = 64;
pub const MAX_NAME_BYTES: usize = 64;

pub struct Saved<'a> {
    pub name: Option<&'a str>,
    pub selected: bool,
    pub region: Definition,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub active_slots: Vec<usize>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub definition: Option<Definition>,
    pub slot: Option<usize>,
    pub new_name: Option<String>,
    pub selection: Option<Selection>,
}

impl Edit {
    pub fn is_clear(&self) -> bool {
        self.definition.is_none() && self.selection.is_none()
    }
}

fn single_root(vmf: &Vmf) -> Result<Option<&Node>, EditError> {
    let mut nodes = roots(vmf);
    let node = nodes.next();
    if nodes.next().is_some() {
        return Err(invalid(
            "multiple metadata blocks; clear them explicitly before replacing the region",
        ));
    }
    Ok(node)
}

fn entry_name(data: &[Node]) -> Result<Option<&str>, EditError> {
    let name = unique(data, "name")?
        .map(|field| {
            field
                .as_str()
                .ok_or_else(|| invalid("region name must be text"))
        })
        .transpose()?;
    if name.is_some_and(|name| name.len() > 256 || name.chars().any(char::is_control)) {
        return Err(invalid(
            "imported region names need one line of at most 256 bytes",
        ));
    }
    Ok(name)
}

pub fn repairable_legacy(vmf: &Vmf) -> bool {
    let Ok(Some(node)) = single_root(vmf) else {
        return false;
    };
    let Some(fields) = node.children().filter(|_| is_entry(node)) else {
        return false;
    };
    entry_name(fields).is_ok()
        && enabled(fields).is_ok()
        && ["mins", "maxs"].into_iter().all(|key| {
            unique(fields, key).is_ok_and(|field| field.is_none_or(|node| node.as_str().is_some()))
        })
        && bounds(fields).is_err()
}

pub fn saved(vmf: &Vmf) -> Result<Vec<Saved<'_>>, EditError> {
    let Some(root) = single_root(vmf)? else {
        return Ok(Vec::new());
    };
    saved_entries(root)
}

fn saved_entries(root: &Node) -> Result<Vec<Saved<'_>>, EditError> {
    let fields = children(root)?;
    let active = enabled(fields)?;
    let legacy = is_entry(root);
    let entries = if legacy {
        std::slice::from_ref(root)
    } else {
        fields
    };
    let mut result = Vec::new();
    for entry in entries.iter().filter(|child| is_entry(child)) {
        if result.len() == MAX_SAVED {
            return Err(invalid(format!(
                "editing supports up to {MAX_SAVED} saved regions"
            )));
        }
        let data = children(entry)?;
        let selected = legacy || enabled(data)?;
        result.push(Saved {
            name: entry_name(data)?,
            selected,
            region: Definition {
                enabled: active && selected,
                bounds: if legacy {
                    bounds(data)?
                } else {
                    box_bounds(data)?
                },
            },
        });
    }
    Ok(result)
}

fn disabled_configuration(entries: &[Saved<'_>], show_lone_box: bool) -> Option<Configuration> {
    let boxes: Vec<_> = entries
        .iter()
        .filter(|entry| entry.selected || (show_lone_box && entries.len() == 1))
        .map(|entry| entry.region.bounds)
        .collect();
    (!boxes.is_empty()).then_some(Configuration {
        enabled: false,
        boxes,
    })
}

pub fn inspect(vmf: &Vmf) -> Result<Option<Configuration>, EditError> {
    if let Some(scope) = active(vmf)? {
        return Ok(Some(scope.into()));
    }
    Ok(disabled_configuration(&saved(vmf)?, true))
}

fn fields_mut(node: &mut Node) -> Result<&mut Vec<Node>, EditError> {
    match &mut node.value {
        Value::Block(fields) => Ok(fields),
        _ => Err(invalid("metadata must be a block")),
    }
}

fn put(nodes: &mut Vec<Node>, key: &str, value: String) {
    if let Some(field) = nodes
        .iter_mut()
        .find(|node| node.key.eq_ignore_ascii_case(key))
    {
        field.value = Value::String(value);
    } else {
        nodes.push(Node::string(key, value));
    }
}

fn set_active(nodes: &mut Vec<Node>, active: bool) {
    put(nodes, "active", u8::from(active).to_string());
}

fn set_box(nodes: &mut Vec<Node>, bounds: Bounds) {
    for (key, point) in [("mins", bounds.mins), ("maxs", bounds.maxs)] {
        put(nodes, key, format!("({})", format_vec3(point)));
    }
}

fn promote(legacy: Node) -> Result<Node, EditError> {
    let Value::Block(nodes) = legacy.value else {
        return Err(invalid("legacy region must be a block"));
    };
    let mut entry = Vec::new();
    let mut shape = Vec::new();
    for field in nodes {
        match field.key.to_ascii_lowercase().as_str() {
            "active" | "name" => entry.push(field),
            "mins" | "maxs" => shape.push(field),
            _ => {
                return Err(invalid(format!(
                    "cannot convert legacy field {} to a named region",
                    field.key
                )));
            }
        }
    }
    entry.push(Node::block("box", shape));
    Ok(Node::block("cordons", vec![Node::block("cordon", entry)]))
}

fn write_legacy(node: &mut Node, region: Definition) -> Result<(), EditError> {
    let nodes = fields_mut(node)?;
    set_active(nodes, region.enabled);
    set_box(nodes, region.bounds.validate()?);
    Ok(())
}

fn select_saved(vmf: &Vmf, selection: &Selection) -> Result<Node, EditError> {
    let slots = &selection.active_slots;
    if !(1..=MAX_ACTIVE).contains(&slots.len()) {
        return Err(invalid(format!("select 1–{MAX_ACTIVE} saved regions")));
    }
    let root = single_root(vmf)?.ok_or_else(|| invalid("no saved regions to select"))?;
    let entries = saved_entries(root)?;
    for (index, slot) in slots.iter().enumerate() {
        if !(1..=entries.len()).contains(slot) {
            return Err(invalid(format!("no saved region in slot {slot}")));
        }
        if slots[..index].contains(slot) {
            return Err(invalid(format!("repeated region slot {slot}")));
        }
    }
    let mut node = root.clone();
    let fields = fields_mut(&mut node)?;
    set_active(fields, selection.enabled);
    if !is_entry(root) {
        for (index, entry) in fields.iter_mut().filter(|node| is_entry(node)).enumerate() {
            let selected = slots.contains(&(index + 1));
            if selected != entries[index].selected {
                set_active(fields_mut(entry)?, selected);
            }
        }
    }
    Ok(node)
}

fn edited_node(vmf: &Vmf, edit: &Edit) -> Result<Option<Node>, EditError> {
    if let Some(selection) = &edit.selection {
        if edit.definition.is_some() || edit.slot.is_some() || edit.new_name.is_some() {
            return Err(invalid(
                "select saved regions without a slot, name or bounds",
            ));
        }
        return select_saved(vmf, selection).map(Some);
    }
    if edit.new_name.is_some() && (edit.slot.is_some() || edit.definition.is_none()) {
        return Err(invalid("a new name requires bounds and no saved slot"));
    }
    if edit.definition.is_none() && edit.slot.is_none() {
        return Ok(None);
    }
    let root = single_root(vmf)?;
    if let Some(legacy) = root.filter(|node| is_entry(node))
        && edit.new_name.is_none()
        && edit.slot.is_none()
        && let Some(region) = edit.definition
        && repairable_legacy(vmf)
    {
        let mut node = legacy.clone();
        write_legacy(&mut node, region)?;
        return Ok(Some(node));
    }
    let entries = saved(vmf)?;
    let target = if let Some(name) = &edit.new_name {
        if entries.len() == MAX_SAVED {
            return Err(invalid(format!("a map can save up to {MAX_SAVED} regions")));
        }
        if name.is_empty()
            || name.trim() != name
            || name.len() > MAX_NAME_BYTES
            || name.contains('"')
            || name.chars().any(char::is_control)
        {
            return Err(invalid(format!(
                "use 1–{MAX_NAME_BYTES} bytes for the name without quotes, control characters or outer spaces"
            )));
        }
        let key = name.to_lowercase();
        if entries
            .iter()
            .any(|entry| entry.name.is_some_and(|name| name.to_lowercase() == key))
        {
            return Err(invalid(format!("a region named {name} already exists")));
        }
        entries.len()
    } else if let Some(slot) = edit.slot {
        if !(1..=entries.len()).contains(&slot) {
            return Err(invalid(format!("no saved region in slot {slot}")));
        }
        slot - 1
    } else if entries.len() <= 1 {
        0
    } else {
        return Err(invalid("choose a saved region slot or a new name"));
    };
    let mut root = match root {
        Some(node) if is_entry(node) && edit.new_name.is_some() => promote(node.clone())?,
        Some(node) => node.clone(),
        None if edit.new_name.is_some() => Node::block("cordons", Vec::new()),
        None => Node::block("cordon", Vec::new()),
    };
    if is_entry(&root) {
        let Some(region) = edit.definition else {
            return Ok(None);
        };
        write_legacy(&mut root, region)?;
        return Ok(Some(root));
    }
    let fields = fields_mut(&mut root)?;
    let Some(region) = edit.definition else {
        let index = fields
            .iter()
            .enumerate()
            .filter(|(_, node)| is_entry(node))
            .nth(target)
            .ok_or_else(|| invalid("saved region disappeared"))?
            .0;
        fields.remove(index);
        if !entries
            .iter()
            .enumerate()
            .any(|(index, entry)| index != target && entry.selected)
        {
            set_active(fields, false);
        }
        return Ok(Some(root));
    };
    let bounds = region.bounds.validate()?;
    set_active(fields, region.enabled);
    if target == entries.len() {
        let mut data = Vec::new();
        if let Some(name) = &edit.new_name {
            data.push(Node::string("name", name));
        }
        data.push(Node::block("box", Vec::new()));
        fields.push(Node::block("cordon", data));
    }
    for (index, entry) in fields.iter_mut().filter(|node| is_entry(node)).enumerate() {
        let data = fields_mut(entry)?;
        if index == target {
            set_active(data, true);
            let shape = data
                .iter_mut()
                .find(|node| node.key.eq_ignore_ascii_case("box"))
                .ok_or_else(|| invalid("one box block is required"))?;
            set_box(fields_mut(shape)?, bounds);
        } else if enabled(data)? {
            set_active(data, false);
        }
    }
    Ok(Some(root))
}

fn checked_edit(
    vmf: &Vmf,
    edit: &Edit,
) -> Result<(Option<Node>, Option<Configuration>), EditError> {
    let replacement = edited_node(vmf, edit)?;
    let display = match active_roots(replacement.iter())? {
        Some(scope) => Some(scope.into()),
        None => match &replacement {
            Some(node) => disabled_configuration(&saved_entries(node)?, false),
            None => None,
        },
    };
    Ok((replacement, display))
}

pub fn validate_edit(
    vmf: &Vmf,
    mut edit: Edit,
) -> Result<(Edit, Option<Configuration>), EditError> {
    let (_, display) = checked_edit(vmf, &edit)?;
    if let Some(selection) = &mut edit.selection {
        selection.active_slots.sort_unstable();
    }
    if edit.definition.is_some()
        && edit.slot.is_none()
        && edit.new_name.is_none()
        && !repairable_legacy(vmf)
        && saved(vmf)?.len() == 1
    {
        edit.slot = Some(1);
    }
    Ok((edit, display))
}

pub fn apply(tx: &mut Transaction, edit: &Edit) -> Result<(), EditError> {
    let (replacement, _) = checked_edit(tx.document().vmf(), edit)?;
    let keys = tx
        .document()
        .vmf()
        .extra
        .iter()
        .filter(|node| {
            is_region(node) && replacement.as_ref().is_none_or(|next| next.key != node.key)
        })
        .map(|node| node.key.clone())
        .collect::<std::collections::BTreeSet<_>>();
    for key in keys {
        tx.set_editor_metadata(&key, None);
    }
    match replacement {
        Some(node) if node.key != "cordon" => {
            let key = node.key.clone();
            tx.set_cordon(None);
            tx.set_editor_metadata(&key, Some(node));
        }
        legacy => tx.set_cordon(legacy),
    }
    Ok(())
}
