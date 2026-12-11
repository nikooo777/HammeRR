use super::{
    Attribute, Decoded, Element, FUNCTION_FIELDS, Field, Property, decode, definition_name,
    function_name, invalid,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

const MAX_PROGRAM_BYTES: usize = 1024 * 1024;
const MAX_OPERATORS_PER_CATEGORY: usize = 32;
const MAX_GRAPH_OPERATORS_PER_CATEGORY: usize = 40;
pub const MAX_PREVIEW_COLLECTIONS: usize = 5;
const MAX_CHILDREN: usize = 3;
const MAX_CHILD_DEPTH: usize = 2;
const MAX_CHILD_DELAY: f32 = 20.0;

#[derive(Debug)]
pub struct Operator {
    pub name: String,
    pub properties: BTreeMap<String, Property>,
}

#[derive(Debug)]
pub struct Child {
    pub delay: f32,
    pub program: Program,
}

#[derive(Debug)]
pub struct Program {
    pub name: String,
    pub properties: BTreeMap<String, Property>,
    pub functions: BTreeMap<String, Vec<Operator>>,
    pub children: Vec<Child>,
}

pub fn program(data: &[u8], name: &str) -> io::Result<Program> {
    let file = decode(data)?;
    let mut definitions = BTreeSet::new();
    let mut selected = None;
    for index in file.elements[0].references(&file.fields, Field::Definitions)? {
        let index = index.ok_or_else(|| invalid("Particle definition root is null"))?;
        if !definitions.insert(index) {
            return Err(invalid("Particle definition root is repeated"));
        }
        let element = &file.elements[index];
        definition_name(element, &file.strings)?;
        if element.name.eq_ignore_ascii_case(name) {
            selected = Some(index);
        }
    }
    let root = selected.ok_or_else(|| invalid("Particle preview definition was not found"))?;
    Preview {
        file: &file,
        definitions,
        ancestors: Vec::new(),
        collections: 0,
        remaining_bytes: MAX_PROGRAM_BYTES,
        remaining_operations: [MAX_GRAPH_OPERATORS_PER_CATEGORY; FUNCTION_FIELDS.len()],
    }
    .build(root)
}

struct Preview<'a> {
    file: &'a Decoded,
    definitions: BTreeSet<usize>,
    ancestors: Vec<usize>,
    collections: usize,
    remaining_bytes: usize,
    remaining_operations: [usize; FUNCTION_FIELDS.len()],
}

impl Preview<'_> {
    fn build(&mut self, index: usize) -> io::Result<Program> {
        let file = self.file;
        let name = &file.elements[index].name;
        self.build_collection(index)
            .map_err(|error| invalid(&format!("{name}: {error}")))
    }

    fn build_collection(&mut self, index: usize) -> io::Result<Program> {
        if self.ancestors.contains(&index) {
            return Err(invalid("Particle preview child hierarchy contains a cycle"));
        }
        if self.ancestors.len() > MAX_CHILD_DEPTH {
            return Err(invalid("Particle preview permits up to two child levels"));
        }
        if self.collections == MAX_PREVIEW_COLLECTIONS {
            return Err(invalid("Particle preview permits up to five collections"));
        }
        if !self.definitions.contains(&index) {
            return Err(invalid(
                "Particle preview child must be a named definition in the same file",
            ));
        }

        let file = self.file;
        let fields = &file.fields;
        let element = &file.elements[index];
        file.check_preview_identity(index)?;
        if file
            .elements
            .iter()
            .enumerate()
            .any(|(other_index, other)| {
                other_index != index
                    && other.name.eq_ignore_ascii_case(&element.name)
                    && file.strings[other.kind] == "DmeParticleSystemDefinition"
            })
        {
            return Err(invalid("Particle preview definition name is ambiguous"));
        }
        if !matches!(
            element.field(fields, Field::PreventNameLookup),
            None | Some(Attribute::Value(Property::Bool(false)))
        ) {
            return Err(invalid(
                "Particle preview requires name-based definition lookup",
            ));
        }
        let references = element.references(fields, Field::Children)?;
        if references.len() > MAX_CHILDREN {
            return Err(invalid(
                "Particle preview permits up to three direct children",
            ));
        }
        if !element.references(fields, Field::Constraints)?.is_empty() {
            return Err(invalid("Particle preview excludes constraints"));
        }
        self.collections += 1;

        let functions = self.build_functions(element)?;
        let omitted = [
            Field::Children,
            Field::Renderers,
            Field::Operators,
            Field::Initializers,
            Field::Emitters,
            Field::Forces,
            Field::Constraints,
        ]
        .map(|field| fields[field as usize]);
        charge(
            &mut self.remaining_bytes,
            size_of::<Program>()
                + (size_of::<Child>() - size_of::<Program>()) * references.len()
                + element.name.len(),
        )?;
        let properties = properties(element, &file.strings, &omitted, &mut self.remaining_bytes)?;

        self.ancestors.push(index);
        let children = references
            .iter()
            .map(|&reference| {
                let (child, delay) = file.preview_child(reference)?;
                Ok(Child {
                    delay,
                    program: self.build(child)?,
                })
            })
            .collect::<io::Result<Vec<_>>>();
        self.ancestors.pop();

        Ok(Program {
            name: element.name.clone(),
            properties,
            functions,
            children: children?,
        })
    }

    fn build_functions(
        &mut self,
        element: &Element,
    ) -> io::Result<BTreeMap<String, Vec<Operator>>> {
        let fields = &self.file.fields;
        let mut functions = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for ((field, category), available) in FUNCTION_FIELDS
            .into_iter()
            .zip(&mut self.remaining_operations)
        {
            let refs = element.references(fields, field)?;
            if refs.len() > MAX_OPERATORS_PER_CATEGORY {
                return Err(invalid(
                    "Particle preview permits up to 32 operations per category in each collection",
                ));
            }
            *available = available.checked_sub(refs.len()).ok_or_else(|| {
                invalid("Particle preview permits up to 40 operations per category across the hierarchy")
            })?;
            let mut operators = Vec::with_capacity(refs.len());
            for index in refs {
                let index = index.ok_or_else(|| invalid("Particle function reference is null"))?;
                if !seen.insert(index) {
                    return Err(invalid("Particle preview repeats an operator element"));
                }
                let function = &self.file.elements[index];
                if function.field(fields, Field::FunctionName).is_none() {
                    return Err(invalid(
                        "Particle preview operator requires an explicit functionName",
                    ));
                }
                let name = function_name(function, &self.file.strings, fields)?;
                charge(
                    &mut self.remaining_bytes,
                    size_of::<Operator>() + name.len(),
                )?;
                operators.push(Operator {
                    name: name.to_owned(),
                    properties: properties(
                        function,
                        &self.file.strings,
                        &[fields[Field::FunctionName as usize]],
                        &mut self.remaining_bytes,
                    )?,
                });
            }
            functions.insert(category.to_owned(), operators);
        }
        Ok(functions)
    }
}

impl Decoded {
    fn check_preview_identity(&self, index: usize) -> io::Result<()> {
        let identity = self.elements[index].identity;
        if identity == [0; 16] {
            return Err(invalid("Particle preview element ID is null"));
        }
        if self
            .elements
            .iter()
            .enumerate()
            .any(|(other_index, element)| other_index != index && element.identity == identity)
        {
            return Err(invalid("Particle preview element ID is ambiguous"));
        }
        Ok(())
    }

    fn preview_child(&self, reference: Option<usize>) -> io::Result<(usize, f32)> {
        let (descriptor_index, child) = self.child_definition(reference)?;
        self.check_preview_identity(descriptor_index)?;
        let descriptor = &self.elements[descriptor_index];
        let (fields, delay) = match descriptor.field(&self.fields, Field::Delay) {
            None => (1, 0.0),
            Some(Attribute::Value(Property::Float(delay)))
                if (0.0..=MAX_CHILD_DELAY).contains(delay) =>
            {
                (2, *delay)
            }
            _ => {
                return Err(invalid(
                    "Particle preview child delay must be finite and within 0–20 seconds",
                ));
            }
        };
        if descriptor.attributes.len() != fields {
            return Err(invalid(
                "Particle preview child has unsupported descriptor attributes",
            ));
        }
        Ok((child, delay))
    }
}

fn properties(
    element: &Element,
    strings: &[String],
    omit: &[Option<usize>],
    remaining: &mut usize,
) -> io::Result<BTreeMap<String, Property>> {
    let mut result = BTreeMap::new();
    for (&key, value) in &element.attributes {
        if omit.contains(&Some(key)) {
            continue;
        }
        let name = &strings[key];
        let text_bytes = match value {
            Attribute::Value(Property::Text(text)) => text.len(),
            _ => 0,
        };
        charge(
            remaining,
            name.len() + text_bytes + size_of::<(String, Property)>(),
        )?;
        let property = match value {
            Attribute::Value(property) => property.clone(),
            _ => Property::Unsupported,
        };
        result.insert(name.to_ascii_lowercase(), property);
    }
    Ok(result)
}

fn charge(remaining: &mut usize, bytes: usize) -> io::Result<()> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(|| invalid("Particle preview program exceeds 1 MiB"))?;
    Ok(())
}
