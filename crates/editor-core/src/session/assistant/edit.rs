use super::*;
use crate::count::count;
use crate::identity::id_string;
use crate::session::{brush_batch::BlockSpec, material_search};
use glam::DVec3;
use map_core::{ObjectId, query};
use schemars::generate::SchemaSettings;

const MAX_SELECTION: usize = 32;
const MAX_BLOCKS: usize = 64;

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Block {
    mins: [f64; 3],
    maxs: [f64; 3],
    material: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Blocks {
    #[schemars(length(min = 1, max = 64))]
    blocks: Vec<Block>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Offset {
    offset: [f64; 3],
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Paint {
    material: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Light {
    origin: [f64; 3],
    rgb: [u8; 3],
    brightness: u16,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Team {
    Terrorist,
    CounterTerrorist,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    origin: [f64; 3],
    team: Team,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "tool",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Edit {
    CreateBlocks(Blocks),
    MoveSelection(Offset),
    DuplicateSelection(Offset),
    SetMaterial(Paint),
    AddLight(Light),
    AddSpawn(Spawn),
}

fn function<T: JsonSchema>(name: &str, description: &str) -> Value {
    let mut generator = SchemaSettings::default()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    json!({"type":"function","function":{
        "name":name, "description":description, "parameters":generator.subschema_for::<T>()
    }})
}

pub(super) fn tools() -> [Value; 6] {
    [
        function::<Blocks>(
            "create_blocks",
            "Create solid axis-aligned world brushes. Use separate walls, floors and ceilings for hollow rooms. Give a Source material name on each block.",
        ),
        function::<Offset>(
            "move_selection",
            "Translate the selected objects by XYZ units with texture lock.",
        ),
        function::<Offset>(
            "duplicate_selection",
            "Copy the selected objects at an XYZ offset.",
        ),
        function::<Paint>(
            "set_material",
            "Paint the selected faces or whole objects with one Source material.",
        ),
        function::<Light>(
            "add_light",
            "Place a point light. RGB channels are 0 to 255. Brightness must be positive.",
        ),
        function::<Spawn>("add_spawn", "Place a CS:S player spawn at a foot position."),
    ]
}

fn check_selection(session: &Session) -> Result<(), String> {
    if session.selection.len() > MAX_SELECTION || session.face_selection.len() > MAX_SELECTION {
        return Err(format!(
            "Select at most {MAX_SELECTION} objects or faces for Ask AI."
        ));
    }
    if !session.component_selection().is_empty() {
        return Err("Finish component editing before using Ask AI.".into());
    }
    Ok(())
}

pub(super) fn context(session: &Session) -> Result<Value, String> {
    check_selection(session)?;
    let doc = session.document();
    let mut selection = Vec::new();
    if session.face_mode() {
        for id in &session.face_selection {
            let (_, solid) =
                map_core::subobject::solid(doc, id.solid).map_err(|error| error.to_string())?;
            let side = solid
                .sides
                .iter()
                .find(|s| s.id == id.side)
                .ok_or("Selected face no longer exists.")?;
            let (lo, hi) =
                query::face_bounds(solid, id.side).ok_or("Cannot measure the selected face.")?;
            selection.push(json!({"brush":id.solid,"side":id.side,"material":side.material,"mins":lo.to_array(),"maxs":hi.to_array()}));
        }
    } else {
        for &id in session.selection() {
            let (lo, hi) = query::bounds(doc, id)
                .ok_or_else(|| format!("Cannot measure {}.", id_string(id)))?;
            let mut object = json!({"id":id_string(id),"mins":lo.to_array(),"maxs":hi.to_array()});
            if let ObjectId::Entity(number) = id {
                let entity = doc
                    .entity(number)
                    .ok_or("Selected entity no longer exists.")?;
                object["class"] = json!(entity.classname());
                object["origin"] = json!(entity.origin().map(|v| v.to_array()));
            }
            selection.push(object);
        }
    }
    let map = doc.vmf();
    Ok(
        json!({"world_brush_count": map.world.solids.len(),"entity_count":map.entities.len(),
        "grid": session.spatial().grid_size, "face_mode":session.face_mode(),"selection":selection}),
    )
}

fn position(p: [f64; 3]) -> Result<DVec3, String> {
    if p.iter()
        .any(|x| !x.is_finite() || x.abs() > crate::spatial::MAX_EXTENT)
    {
        return Err("Enter a position within the map limits.".into());
    }
    Ok(DVec3::from_array(p))
}

fn check_material(session: &Session, material: &str) -> Result<(), String> {
    let name = material_search::material_name(material)?;
    if !material.eq_ignore_ascii_case(&name)
        || name.len() > map_core::block_batch::MAX_MATERIAL_BYTES
    {
        return Err("Use a material name without a materials/ prefix or .vmt extension.".into());
    }
    let path = format!("materials/{name}.vmt");
    if !session
        .game()
        .contains(&path)
        .map_err(|err| format!("Cannot check {path}: {err}"))?
    {
        return Err(format!("Cannot find {path} in the current content."));
    }
    Ok(())
}

impl Edit {
    pub(super) fn review(&self, session: &Session) -> Result<String, String> {
        check_selection(session)?;
        let mut details = Vec::new();
        match self {
            Self::CreateBlocks(plan) => {
                if !(1..=MAX_BLOCKS).contains(&plan.blocks.len()) {
                    return Err(format!(
                        "Ask AI can add 1 to {MAX_BLOCKS} brushes at a time."
                    ));
                }
                let mut materials = std::collections::BTreeSet::new();
                for block in &plan.blocks {
                    map_core::block_batch::validate_bounds(block.mins.into(), block.maxs.into())
                        .map_err(|error| error.to_string())?;
                    if materials.insert(&block.material) {
                        check_material(session, &block.material)?;
                    }
                    details.push(format!(
                        "{:?} to {:?} · {}",
                        block.mins, block.maxs, block.material
                    ));
                }
                details.insert(
                    0,
                    format!("Create {}", count(plan.blocks.len(), "brush", "brushes")),
                );
            }
            Self::MoveSelection(step) | Self::DuplicateSelection(step) => {
                if session.face_mode() || session.selection.is_empty() {
                    return Err("Select whole objects to move or copy.".into());
                }
                let offset = DVec3::from_array(step.offset);
                if offset == DVec3::ZERO {
                    return Err("The offset must move the objects.".into());
                }
                session.object_translation_bounds(&session.selected_ids(), offset)?;
                for &id in session.selection() {
                    if let ObjectId::Entity(n) = id
                        && let Some(origin) = session.document().entity(n).and_then(|e| e.origin())
                        && origin + offset == origin
                    {
                        return Err(format!("The offset is too small to move entity {n}."));
                    }
                }
                let verb = if matches!(self, Self::MoveSelection(_)) {
                    "Move"
                } else {
                    "Duplicate"
                };
                details.push(format!("{verb} by {:?}", step.offset));
                details.extend(session.selection().iter().copied().map(id_string));
            }
            Self::SetMaterial(paint) => {
                if session.material_targets().is_empty()
                    || (!session.face_mode()
                        && session.selection().iter().any(|id| {
                            matches!(id, ObjectId::Entity(n) if session.document().entity(*n).is_none_or(|entity| entity.solids.is_empty()))
                        }))
                {
                    return Err("Select faces or brushes to paint.".into());
                }
                check_material(session, &paint.material)?;
                details.push(format!("Paint with {}", paint.material));
                if session.face_mode() {
                    details.extend(
                        session
                            .face_selection
                            .iter()
                            .map(|f| format!("Brush {} · face {}", f.solid, f.side)),
                    );
                } else {
                    details.extend(session.selection().iter().copied().map(id_string));
                }
            }
            Self::AddLight(light) => {
                position(light.origin)?;
                if light.brightness == 0 {
                    return Err("Light brightness must be positive.".into());
                }
                details.push(format!(
                    "Point light at {:?}\nRGB {:?} · brightness {}",
                    light.origin, light.rgb, light.brightness
                ));
            }
            Self::AddSpawn(spawn) => {
                position(spawn.origin)?;
                details.push(format!("{} at {:?}", spawn.team.class(), spawn.origin));
            }
        }
        Ok(details.join("\n"))
    }

    pub(super) fn apply(&self, session: &mut Session) -> Result<(), String> {
        let actor = Actor::Agent;
        let revision = session.document().revision();
        match self {
            Self::CreateBlocks(plan) => {
                let blocks: Vec<_> = plan
                    .blocks
                    .iter()
                    .map(|block| BlockSpec {
                        mins: Some(block.mins),
                        maxs: Some(block.maxs),
                        material: Some(block.material.clone()),
                        ..BlockSpec::default()
                    })
                    .collect();
                session.create_blocks(actor, &blocks, false)?;
            }
            Self::MoveSelection(step) => {
                session.move_objects(actor, &session.selected_ids(), step.offset.into(), true)?;
            }
            Self::DuplicateSelection(step) => {
                session.duplicate_objects(actor, &session.selected_ids(), step.offset.into())?;
            }
            Self::SetMaterial(paint) => {
                let changed =
                    session.apply_material(actor, &session.material_targets(), &paint.material)?;
                if changed == 0 {
                    return Err("No face changed. Check the material and selection.".into());
                }
            }
            Self::AddLight(light) => {
                let [r, g, b] = light.rgb;
                let value = format!("{r} {g} {b} {}", light.brightness);
                session.create_entity(
                    actor,
                    "light",
                    Some(light.origin.into()),
                    BTreeMap::from([("_light".into(), value)]),
                )?;
            }
            Self::AddSpawn(spawn) => {
                session.create_entity(
                    actor,
                    spawn.team.class(),
                    Some(spawn.origin.into()),
                    BTreeMap::new(),
                )?;
            }
        }
        if session.document().revision() == revision {
            return Err("The proposed edit made no change to the map.".into());
        }
        Ok(())
    }
}

impl Team {
    fn class(&self) -> &'static str {
        match self {
            Self::Terrorist => "info_player_terrorist",
            Self::CounterTerrorist => "info_player_counterterrorist",
        }
    }
}
