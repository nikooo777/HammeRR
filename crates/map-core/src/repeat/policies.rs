use super::*;

pub const MAX_AFFIX_BYTES: usize = 32;
pub const MAX_NAME_INDEX: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameStyle {
    #[default]
    SourceSuffix,
    IndexedPrefix,
    Same,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Naming {
    pub style: NameStyle,
    pub prefix: String,
    pub suffix: String,
    pub start_index: u32,
}

impl Default for Naming {
    fn default() -> Self {
        Self {
            style: NameStyle::SourceSuffix,
            prefix: String::new(),
            suffix: "_copy".into(),
            start_index: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InternalReferences {
    #[default]
    Remap,
    KeepOriginal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExternalReferences {
    #[default]
    Keep,
    Reject,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policies {
    pub naming: Naming,
    pub internal: InternalReferences,
    pub external: ExternalReferences,
}

impl Policies {
    pub(super) fn validate(&self, count: u32) -> std::result::Result<(), EditError> {
        if self.naming.style == NameStyle::Same {
            return Ok(());
        }
        for (label, value) in [
            ("prefix", &self.naming.prefix),
            ("suffix", &self.naming.suffix),
        ] {
            if value.len() > MAX_AFFIX_BYTES
                || value
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '*' | '?' | ',' | '"' | '!'))
            {
                return Err(invalid(format!(
                    "Naming {label} must fit {MAX_AFFIX_BYTES} UTF-8 bytes without control, wildcard, comma, quote or ! characters"
                )));
            }
        }
        if self.naming.start_index == 0
            || self
                .naming
                .start_index
                .checked_add(count.saturating_sub(1))
                .is_none_or(|last| last > MAX_NAME_INDEX)
        {
            return Err(invalid(format!(
                "Naming indices must stay between 1 and {MAX_NAME_INDEX}"
            )));
        }
        Ok(())
    }
}

pub(super) fn own_path_names(
    source: &Document,
    names: &SourceNames,
) -> std::result::Result<(), EditError> {
    let mut similar = BTreeMap::<_, Vec<&(u32, String)>>::new();
    for member in names.values().flatten() {
        let key = connections::native_name_key(&member.1);
        similar.entry(key).or_default().push(member);
    }
    let needs_own_name = |(id, _): &&(u32, String)| {
        let entity = source.entity(*id);
        entity.is_some_and(references::needs_own_name)
    };
    for members in similar.values().filter(|members| members.len() > 1) {
        let Some(path) = members.iter().copied().find(needs_own_name) else {
            continue;
        };
        let others = members.iter().map(|(_, name)| name);
        let mut others = others.filter(|name| !name.eq_ignore_ascii_case(&path.1));
        let other = others.next().unwrap_or(&path.1);
        return Err(invalid(references::shared_path_name(&path.1, other)));
    }
    Ok(())
}

#[derive(Clone)]
pub(crate) struct PlannedName {
    source: std::ops::Range<usize>,
    after: String,
}

impl PlannedName {
    pub(crate) fn spelled_like(&self, name: &str) -> String {
        let mut spelled = self.after.clone();
        spelled.replace_range(self.source.clone(), name);
        spelled
    }
}

pub(crate) type PlannedNames = BTreeMap<String, PlannedName>;

fn same_names(
    document: &Document,
    names: &SourceNames,
    scan: &[references::Reference],
) -> std::result::Result<PlannedNames, EditError> {
    let entities = document.vmf().entities.iter();
    let entities = entities
        .map(|entity| (entity.id, entity))
        .collect::<BTreeMap<_, _>>();
    let members = names.values().flatten();
    let members = members.filter_map(|(id, name)| Some((name.as_str(), *entities.get(id)?)));
    let members = members.collect::<Vec<_>>();
    let on_path = members
        .iter()
        .find(|(_, entity)| references::needs_own_name(entity));
    if let Some((name, _)) = on_path {
        return Err(invalid(format!(
            "Copies cannot share the name {name}. Path nodes and trains need a name of their own"
        )));
    }
    let visible = members.into_iter();
    let visible = visible.filter(|(_, entity)| !light::is_left_out(entity));
    let members = visible.map(|(name, entity)| (name, (name, Recipient::of(entity))));
    let members = members.collect::<NameIndex<_>>();
    let mut work = Work::new();
    for reference in scan {
        if !reference.read_as_name || !reference.picks_one() {
            continue;
        }
        let holders = reference.holders_in(&members, &mut work);
        let mut holders = holders.map_err(too_many_links)?.into_iter();
        if let Some((name, _)) = holders.find(|(_, recipient)| reference.accepts(*recipient)) {
            return Err(invalid(format!(
                "Copies cannot share the name {name}. Entity {} can use only one entity with that name",
                reference.source
            )));
        }
    }
    Ok(names
        .iter()
        .map(|(key, members)| {
            let name = members[0].1.clone();
            let planned = PlannedName {
                source: 0..name.len(),
                after: name,
            };
            (key.clone(), planned)
        })
        .collect())
}

pub(super) fn planned_names_with(
    source: &Document,
    tx: &Transaction,
    catalog: &Catalog,
    names: &SourceNames,
    scan: &[references::Reference],
    count: u32,
    policies: &Policies,
) -> std::result::Result<Vec<PlannedNames>, EditError> {
    let document = tx.document();
    policies.validate(count)?;
    if policies.naming.style == NameStyle::Same {
        return same_names(document, names, scan).map(|batch| vec![batch; count as usize]);
    }
    let mut occupied = document
        .vmf()
        .entities
        .iter()
        .flat_map(|entity| &entity.properties.0)
        .filter(|(key, _)| key.eq_ignore_ascii_case("targetname"))
        .map(|(_, name)| name.as_str())
        .chain(
            tx.recipients_in_instances()
                .iter()
                .map(|child| child.name.as_str()),
        )
        .chain(catalog.classes().map(|class| class.name.as_str()))
        .chain(
            [source, document]
                .into_iter()
                .flat_map(|document| &document.vmf().entities)
                .filter_map(|entity| entity.classname()),
        )
        .map(connections::native_name_key)
        .collect::<BTreeSet<_>>();
    let mut made = Vec::new();
    let mut batches = Vec::with_capacity(count as usize);
    for offset in 0..count {
        let index = policies.naming.start_index + offset;
        let naming = &policies.naming;
        let mut batch = BTreeMap::new();
        for (key, members) in names {
            let (_, name) = &members[0];
            let (start, ending) = match naming.style {
                NameStyle::SourceSuffix => {
                    (naming.prefix.clone(), format!("{}{index}", naming.suffix))
                }
                NameStyle::IndexedPrefix => {
                    (format!("{}{index}_", naming.prefix), naming.suffix.clone())
                }
                NameStyle::Same => (String::new(), String::new()),
            };
            let stem = format!("{start}{name}{ending}");
            let mut candidate = stem.clone();
            let mut collision = 2_u64;
            while occupied.contains(&connections::native_name_key(&candidate)) {
                candidate = format!("{stem}_{collision}");
                collision += 1;
            }
            if candidate.trim() != candidate || candidate.len() > MAX_NAME_BYTES {
                return Err(invalid(format!(
                    "Generated name for {name} must be trimmed and fit {MAX_NAME_BYTES} UTF-8 bytes"
                )));
            }
            occupied.insert(connections::native_name_key(&candidate));
            let planned = PlannedName {
                source: start.len()..start.len() + name.len(),
                after: candidate,
            };
            made.extend(members.iter().map(|(_, name)| planned.spelled_like(name)));
            batch.insert(key.clone(), planned);
        }
        batches.push(batch);
    }
    keep_made_names_free(&made, scan)?;
    Ok(batches)
}

fn keep_made_names_free(
    made: &[String],
    scan: &[references::Reference],
) -> std::result::Result<(), EditError> {
    let made = made.iter().map(|name| (name.as_str(), name));
    let made = made.collect::<NameIndex<_>>();
    let mut work = Work::new();
    for reference in scan {
        let reached = reference.holders_in(&made, &mut work);
        if let Some(name) = reached.map_err(too_many_links)?.first() {
            return Err(invalid(format!(
                "Generated name {name} would acquire an existing reference; change the naming policy before repeating"
            )));
        }
    }
    Ok(())
}
