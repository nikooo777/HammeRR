use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use source_formats::entity_resources::ModelUse;
use source_formats::gamefs::GameFs;
use source_formats::keyvalues::{self, Node};
use source_formats::model::model_metadata;

const FILE: &str = "scripts/propdata.txt";

struct Definition {
    base: Option<String>,
    allow_static: bool,
}

pub(super) struct Metadata {
    prop: Option<Definition>,
    pub bone_followers: bool,
}

type Definitions = BTreeMap<String, Result<Definition, String>>;

#[derive(Default)]
pub(super) struct Bases(OnceCell<Result<Definitions, String>>);

fn field<'a>(nodes: &'a [Node], name: &str) -> Result<Option<&'a Node>, String> {
    let mut values = nodes
        .iter()
        .filter(|node| node.key.eq_ignore_ascii_case(name));
    let value = values.next();
    if values.next().is_some() {
        return Err(format!("Duplicate {name} field"));
    }
    Ok(value)
}

fn definition(node: &Node) -> Result<Definition, String> {
    let nodes = node
        .children()
        .ok_or_else(|| format!("{} must be a block", node.key))?;
    let value = |name| {
        field(nodes, name)?
            .map(|n| n.as_str().ok_or_else(|| format!("{name} must be a value")))
            .transpose()
    };
    let base = value("base")?
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let allow_static = match value("allowstatic")? {
        None => false,
        Some(raw) => {
            raw.trim()
                .parse::<i32>()
                .map_err(|_| "Invalid allowstatic")?
                != 0
        }
    };
    Ok(Definition { base, allow_static })
}

impl Metadata {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let Some(text) = model_metadata(bytes).map_err(|e| e.to_string())? else {
            return Ok(Self {
                prop: None,
                bone_followers: false,
            });
        };
        let nodes = keyvalues::parse_lenient_bounded(text, 32, 4096).map_err(|e| e.to_string())?;
        let [root] = nodes.as_slice() else {
            return Err("Expected one MDL metadata block".into());
        };
        let fields = root.children().ok_or("Invalid MDL metadata block")?;
        Ok(Self {
            prop: field(fields, "prop_data")?.map(definition).transpose()?,
            bone_followers: field(fields, "bone_followers")?.is_some(),
        })
    }
}

fn load(game: &GameFs, bytes: &mut usize) -> Result<Definitions, String> {
    let data = super::read(game, FILE, 1024 * 1024, bytes)?;
    let text = std::str::from_utf8(&data).map_err(|e| e.to_string())?;
    let nodes = keyvalues::parse_lenient_bounded(text, 32, 32768).map_err(|e| e.to_string())?;
    let [root] = nodes.as_slice() else {
        return Err("Expected one prop data root".into());
    };
    let mut bases = BTreeMap::new();
    for node in root.children().ok_or("Expected a prop data block")? {
        let key = node.key.to_ascii_lowercase();
        if bases.insert(key.clone(), definition(node)).is_some() {
            bases.insert(key, Err(format!("Duplicate prop_data base {}", node.key)));
        }
    }
    Ok(bases)
}

impl Bases {
    pub fn validate(
        &self,
        game: &GameFs,
        usage: ModelUse,
        data: &Metadata,
        bytes: &mut usize,
    ) -> Result<(), String> {
        let Some(mut def) = data.prop.as_ref() else {
            if usage == ModelUse::Physics {
                return Err("CS:S removes prop_physics without prop_data. Choose a physics model or use prop_physics_override".into());
            }
            return Ok(());
        };
        let mut allow_static = def.allow_static;
        let mut seen = BTreeSet::new();
        while let Some(base) = &def.base {
            if !seen.insert(base) {
                return Err(format!("Cyclic prop_data base {base} in {FILE}"));
            }
            if seen.len() > 32 {
                return Err(format!("More than 32 nested prop_data bases in {FILE}"));
            }
            let defs = self
                .0
                .get_or_init(|| load(game, bytes))
                .as_ref()
                .map_err(|e| format!("{FILE}: {e}"))?;
            def = defs
                .get(base)
                .ok_or_else(|| format!("Missing prop_data base {base} in {FILE}"))?
                .as_ref()
                .map_err(|e| format!("{FILE}: {e}"))?;
            allow_static |= def.allow_static;
        }
        if usage == ModelUse::Dynamic && !allow_static {
            return Err("CS:S removes prop_dynamic with physics-only prop_data. Use prop_physics or prop_dynamic_override".into());
        }
        Ok(())
    }
}
