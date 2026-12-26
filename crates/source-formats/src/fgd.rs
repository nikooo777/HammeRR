use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

mod loading;
mod metadata;

use loading::{Budget, MAX_FIELD_BYTES, MAX_FILE_BYTES, helper_bytes};
pub use metadata::{
    AutoVisGroup, HAMMERPLUSPLUS_FGD_VERSION, MAX_AUTO_VIS_CLASSES, MAX_AUTO_VIS_GROUPS,
    MAX_AUTO_VIS_SOURCES, MAX_MATERIAL_EXCLUSIONS, MAX_METADATA_NAME_BYTES,
    MAX_VERSION_DECLARATIONS, MaterialExclusion, MetadataSource, VersionDeclaration,
};

const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassKind {
    Base,
    Point,
    Solid,
}

impl ClassKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Point => "point",
            Self::Solid => "solid",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub name: String,
    pub kind: String,
    pub label: String,
    pub description: String,
    pub default: Option<String>,
    pub choices: Vec<Choice>,
    pub read_only: bool,
}

impl Property {
    pub fn default_value(&self) -> Option<String> {
        if self.kind == "flags" && self.default.is_none() {
            let mask = self
                .choices
                .iter()
                .filter(|choice| choice.selected)
                .fold(0, |mask, choice| {
                    mask | choice.value.parse::<u64>().unwrap_or_default()
                });
            Some(mask.to_string())
        } else {
            self.default.clone()
        }
    }

    pub fn validate(&self, value: &str) -> Result<(), String> {
        let valid = match self.kind.as_str() {
            "integer" => value.parse::<i64>().is_ok(),
            "flags" => value.parse::<u64>().is_ok(),
            "angle" if self.name.eq_ignore_ascii_case("angles") => vector(value, 3).is_some(),
            "angle" => vector(value, 3).is_some() || number(value).is_some(),
            "float" => number(value).is_some(),
            "bool" | "boolean" => matches!(value, "0" | "1"),
            "vector" | "origin" => vector(value, 3).is_some(),
            "color255" => vector(value, 3)
                .or_else(|| vector(value, 4))
                .is_some_and(|values| {
                    values[..3]
                        .iter()
                        .all(|v| v.fract() == 0.0 && (-1.0..=255.0).contains(v))
                        && values.get(3).is_none_or(|v| *v >= 0.0)
                }),
            "color1" => vector(value, 3)
                .is_some_and(|values| values.iter().all(|v| (0.0..=1.0).contains(v))),
            "choices" => {
                self.choices.is_empty()
                    || self.default.as_deref() == Some(value)
                    || self.choices.iter().any(|choice| choice.value == value)
            }
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(format!(
                "{} expects {}, got {value:?}",
                self.name, self.kind
            ))
        }
    }
}

fn number(value: &str) -> Option<f64> {
    value.parse::<f64>().ok().filter(|v| v.is_finite())
}

pub fn vector(value: &str, size: usize) -> Option<Vec<f64>> {
    let values = value
        .split_whitespace()
        .map(number)
        .collect::<Option<Vec<_>>>()?;
    (values.len() == size).then_some(values)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Io {
    pub name: String,
    pub kind: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    pub name: String,
    pub arguments: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    pub name: String,
    pub kind: ClassKind,
    pub description: String,
    pub bases: Vec<String>,
    pub helpers: Vec<Helper>,
    pub properties: Vec<Property>,
    pub inputs: Vec<Io>,
    pub outputs: Vec<Io>,
}

impl Class {
    pub fn property(&self, name: &str) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| property.name.eq_ignore_ascii_case(name))
    }

    pub fn defaults(&self) -> BTreeMap<String, String> {
        self.properties
            .iter()
            .filter(|property| !property.read_only)
            .filter_map(|property| {
                property
                    .default_value()
                    .map(|value| (property.name.clone(), value))
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapSize {
    pub authored: [i32; 2],
    pub bounds: [i32; 2],
    pub source: Option<PathBuf>,
    pub line: usize,
}

#[derive(Clone, Default, Debug)]
pub struct Catalog {
    concrete: BTreeMap<String, String>,
    classes: BTreeMap<String, Class>,
    pub sources: Vec<PathBuf>,
    pub map_size: Option<MapSize>,
    pub material_exclusions: Vec<MaterialExclusion>,
    pub auto_visgroups: Vec<AutoVisGroup>,
    pub versions: Vec<VersionDeclaration>,
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut check = || Ok(());
        let mut budget = Budget::new(&mut check);
        let declarations = Parser::new(text, &mut budget)?.parse()?;
        let mut raw = RawCatalog::default();
        for declaration in declarations {
            match declaration {
                Declaration::Include(_) => {
                    return Err("use Catalog::load to resolve FGD includes".into());
                }
                declaration => raw.insert(declaration, None, &mut budget)?,
            }
        }
        Self::resolve(raw, Vec::new(), &mut budget)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_controlled(path, &mut || Ok(()))
    }

    pub fn load_controlled(
        path: &Path,
        check: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<Self, String> {
        let mut budget = Budget::new(check);
        let mut raw = RawCatalog::default();
        let mut sources = Vec::new();
        load(path, &mut raw, &mut sources, &mut Vec::new(), &mut budget)?;
        Self::resolve(raw, sources, &mut budget)
    }

    fn resolve(
        raw: RawCatalog,
        sources: Vec<PathBuf>,
        budget: &mut Budget<'_>,
    ) -> Result<Self, String> {
        let extensions = prepare_extensions(&raw, budget)?;
        let mut classes = BTreeMap::new();
        let mut concrete = BTreeMap::new();
        for (name, class) in &raw.classes {
            if class.kind != ClassKind::Base {
                budget.metadata(name)?;
                if let Some(other) = concrete.insert(name.to_ascii_lowercase(), name.clone()) {
                    return Err(format!(
                        "Ambiguous FGD entity classes {other:?} and {name:?} differ only by case"
                    ));
                }
            }
            resolve(
                name,
                &raw,
                &extensions,
                &mut classes,
                &mut Vec::new(),
                budget,
            )?;
        }
        let stock_fx = raw
            .classes
            .get("RenderFxChoices")
            .filter(|base| base.kind == ClassKind::Base)
            .and_then(|base| base.property("renderfx"))
            .filter(|field| {
                !field.read_only
                    && field.kind == "choices"
                    && field
                        .choices
                        .iter()
                        .map(|choice| choice.value.as_str())
                        .eq([
                            "0", "1", "2", "3", "4", "9", "10", "11", "12", "13", "5", "6", "7",
                            "8", "14", "15", "16", "23", "24", "26",
                        ])
            });
        for class in classes.values_mut() {
            if let Some(stock) = stock_fx
                && class.kind == ClassKind::Point
                && crate::render_color::is_dynamic_prop_class(&class.name)
                && let Some(field) = class.properties.iter_mut().find(|field| **field == *stock)
            {
                let (fx, label) = crate::render_color::RenderFx::EXPLODE_CHOICE;
                field.choices.push(Choice {
                    value: (fx as u8).to_string(),
                    label: label.into(),
                    selected: false,
                });
            }
            if crate::sound::uses_soundscape(&class.name)
                && let Some(field) = class.properties.iter_mut().find(|field| {
                    field.name.eq_ignore_ascii_case("soundscape") && field.kind == "choices"
                })
            {
                field.kind = "soundscape".into();
                field.choices.clear();
            }
        }
        Ok(Self {
            concrete,
            classes,
            sources,
            map_size: raw.map_size,
            material_exclusions: raw.metadata.material_exclusions,
            auto_visgroups: raw.metadata.auto_visgroups,
            versions: raw.metadata.versions,
        })
    }

    pub fn classes(&self) -> impl Iterator<Item = &Class> {
        self.classes
            .values()
            .filter(|class| class.kind != ClassKind::Base)
    }

    pub fn class(&self, name: &str) -> Option<&Class> {
        self.classes
            .get(self.concrete.get(&name.to_ascii_lowercase())?)
    }

    /// Accepts a canonical material name relative to materials/, including its filename.
    pub fn material_excluded(&self, name: &str) -> bool {
        metadata::material_excluded(&self.material_exclusions, name)
    }
}

struct Extension {
    class: Class,
    bases: Vec<Class>,
}

#[derive(Default)]
struct RawCatalog {
    classes: BTreeMap<String, Class>,
    extensions: Vec<Extension>,
    map_size: Option<MapSize>,
    metadata: metadata::Metadata,
}

impl RawCatalog {
    fn insert(
        &mut self,
        declaration: Declaration,
        source: Option<&Path>,
        budget: &mut Budget<'_>,
    ) -> Result<(), String> {
        match declaration {
            Declaration::Class(class) => {
                self.classes.insert(class.name.clone(), class);
            }
            Declaration::Extend(class) => {
                let mut bases = Vec::new();
                let mut resolved = BTreeMap::new();
                for name in &class.bases {
                    bases.push(resolve(
                        name,
                        self,
                        &BTreeMap::new(),
                        &mut resolved,
                        &mut Vec::new(),
                        budget,
                    )?);
                }
                self.extensions.push(Extension { class, bases });
            }
            Declaration::MapSize(mut size) => {
                if size.authored[0] != size.authored[1] {
                    size.source = source.map(Path::to_path_buf);
                    self.map_size = Some(size);
                }
            }
            Declaration::MaterialExclusion(exclusion) => {
                self.metadata.exclusion(exclusion, source, budget)?;
            }
            Declaration::AutoVisGroup(group) => {
                self.metadata.group(group, source, budget)?;
            }
            Declaration::Version(version) => {
                self.metadata.version(version, source, budget)?;
            }
            Declaration::Include(_) => unreachable!(),
        }
        Ok(())
    }
}

fn load(
    path: &Path,
    raw: &mut RawCatalog,
    sources: &mut Vec<PathBuf>,
    active: &mut Vec<PathBuf>,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    budget.poll()?;
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if active.contains(&path) || active.len() >= MAX_DEPTH {
        return Err(format!(
            "FGD include cycle or excessive depth at {}",
            path.display()
        ));
    }
    if sources.contains(&path) {
        return Ok(());
    }
    let bytes = budget
        .read(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let declarations = Parser::new(&text, budget)
        .and_then(Parser::parse)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    active.push(path.clone());
    for declaration in declarations {
        match declaration {
            Declaration::Include(include) => load(
                &path
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join(include.replace('\\', "/")),
                raw,
                sources,
                active,
                budget,
            )?,
            declaration => raw
                .insert(declaration, Some(&path), budget)
                .map_err(|error| format!("{}: {error}", path.display()))?,
        }
    }
    active.pop();
    sources.push(path);
    Ok(())
}

fn resolve(
    name: &str,
    raw: &RawCatalog,
    extensions: &BTreeMap<String, Vec<Class>>,
    resolved: &mut BTreeMap<String, Class>,
    active: &mut Vec<String>,
    budget: &mut Budget<'_>,
) -> Result<Class, String> {
    budget.poll()?;
    if let Some(class) = resolved.get(name) {
        budget.copy_class(class)?;
        return Ok(class.clone());
    }
    if active.iter().any(|item| item == name) || active.len() >= MAX_DEPTH {
        return Err(format!(
            "FGD inheritance cycle or excessive depth at {name}"
        ));
    }
    let own = raw
        .classes
        .get(name)
        .ok_or_else(|| format!("unknown FGD base class {name}"))?;
    budget.copy_class(own)?;
    let mut class = own.clone();
    class.properties.clear();
    class.inputs.clear();
    class.outputs.clear();
    class.helpers.clear();
    active.push(name.into());
    for base in &own.bases {
        let parent = resolve(base, raw, extensions, resolved, active, budget)?;
        merge(&mut class, &parent, true, budget)?;
    }
    merge(&mut class, own, true, budget)?;
    if let Some(extensions) = extensions.get(name) {
        for extension in extensions {
            merge(&mut class, extension, false, budget)?;
        }
    }
    active.pop();
    budget.copy_class(&class)?;
    resolved.insert(name.into(), class.clone());
    Ok(class)
}

fn prepare_extensions(
    raw: &RawCatalog,
    budget: &mut Budget<'_>,
) -> Result<BTreeMap<String, Vec<Class>>, String> {
    let mut patches: BTreeMap<String, Vec<Class>> = BTreeMap::new();
    for extension in &raw.extensions {
        budget.poll()?;
        if !raw.classes.contains_key(&extension.class.name) {
            continue;
        }
        let mut inherited = extension.class.clone();
        budget.copy_class(&inherited)?;
        inherited.properties.clear();
        inherited.inputs.clear();
        inherited.outputs.clear();
        inherited.helpers.clear();
        let mut resolved = BTreeMap::new();
        for captured in &extension.bases {
            // Native extension bases retain property slots until application, while I/O is copied at declaration.
            let current = resolve(
                &captured.name,
                raw,
                &patches,
                &mut resolved,
                &mut Vec::new(),
                budget,
            )?;
            let mut parent = captured.clone();
            budget.copy_class(&parent)?;
            parent.helpers.clear();
            for property in &mut parent.properties {
                let mut replacement = None;
                for candidate in &current.properties {
                    budget.work(property.name.len() + candidate.name.len() + 1)?;
                    if property.name.eq_ignore_ascii_case(&candidate.name) {
                        replacement = Some(candidate);
                        break;
                    }
                }
                let candidate = replacement.ok_or_else(|| {
                    format!(
                        "FGD extension base {} no longer contains captured property {}; replacing captured base members is unsupported",
                        captured.name, property.name
                    )
                })?;
                budget.property(candidate)?;
                *property = candidate.clone();
            }
            merge(&mut inherited, &parent, true, budget)?;
        }
        merge(&mut inherited, &extension.class, true, budget)?;
        patches
            .entry(extension.class.name.clone())
            .or_default()
            .push(inherited);
    }
    Ok(patches)
}

fn merge(
    class: &mut Class,
    other: &Class,
    inherit_flags: bool,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    for property in &other.properties {
        budget.property(property)?;
        let mut property = property.clone();
        if inherit_flags && property.kind == "flags" {
            let mut previous = None;
            for candidate in &class.properties {
                budget.work(candidate.name.len() + property.name.len() + 1)?;
                if candidate.name.eq_ignore_ascii_case(&property.name) {
                    previous = Some(candidate);
                    break;
                }
            }
            if let Some(previous) = previous.filter(|previous| previous.kind == "flags") {
                budget.property(previous)?;
                let mut choices = previous.choices.clone();
                for choice in &property.choices {
                    budget.choice(choice)?;
                    upsert(&mut choices, choice.clone(), |item| &item.value, budget)?;
                }
                property.choices = choices;
            }
        }
        upsert(&mut class.properties, property, |item| &item.name, budget)?;
    }
    for input in &other.inputs {
        budget.io(input)?;
        upsert(&mut class.inputs, input.clone(), |item| &item.name, budget)?;
    }
    for output in &other.outputs {
        budget.io(output)?;
        upsert(
            &mut class.outputs,
            output.clone(),
            |item| &item.name,
            budget,
        )?;
    }
    for (index, helper) in other.helpers.iter().enumerate() {
        let mut earlier = false;
        for previous in &other.helpers[..index] {
            budget.work(previous.name.len() + helper.name.len() + 1)?;
            if previous.name.eq_ignore_ascii_case(&helper.name) {
                earlier = true;
                break;
            }
        }
        if !earlier {
            let mut index = 0;
            while index < class.helpers.len() {
                budget.work(
                    class.helpers[index].name.len() + helper.name.len() + class.helpers.len() + 1,
                )?;
                if class.helpers[index].name.eq_ignore_ascii_case(&helper.name) {
                    class.helpers.remove(index);
                } else {
                    index += 1;
                }
            }
        }
        let mut duplicate = false;
        for previous in &class.helpers {
            budget.work(helper_bytes(previous) + helper_bytes(helper) + 1)?;
            if previous == helper {
                duplicate = true;
                break;
            }
        }
        if !duplicate {
            budget.helper(helper)?;
            class.helpers.push(helper.clone());
        }
    }
    Ok(())
}

fn upsert<T>(
    items: &mut Vec<T>,
    value: T,
    name: impl Fn(&T) -> &str,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    for item in items.iter_mut() {
        budget.work(name(item).len() + name(&value).len() + 1)?;
        if name(item).eq_ignore_ascii_case(name(&value)) {
            *item = value;
            return Ok(());
        }
    }
    items.push(value);
    Ok(())
}

enum Declaration {
    Include(String),
    Class(Class),
    Extend(Class),
    MapSize(MapSize),
    MaterialExclusion(MaterialExclusion),
    AutoVisGroup(AutoVisGroup),
    Version(VersionDeclaration),
}

struct Token {
    text: String,
    offset: usize,
    quoted: bool,
}

struct Parser<'a, 'b, 'c> {
    source: &'a str,
    tokens: Vec<Token>,
    index: usize,
    lines: Vec<usize>,
    budget: &'b mut Budget<'c>,
}

impl<'a, 'b, 'c> Parser<'a, 'b, 'c> {
    fn new(source: &'a str, budget: &'b mut Budget<'c>) -> Result<Self, String> {
        budget.start_scan()?;
        if source.len() > MAX_FILE_BYTES {
            return Err(format!("FGD input exceeds {MAX_FILE_BYTES} bytes"));
        }
        let mut tokens = Vec::new();
        let mut chars = source.char_indices().peekable();
        while let Some((offset, character)) = chars.next() {
            budget.scan(offset)?;
            if character.is_whitespace() || character == '\u{feff}' {
                continue;
            }
            if character == '/' && chars.peek().is_some_and(|(_, c)| *c == '/') {
                for (at, c) in chars.by_ref() {
                    budget.scan(at)?;
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }
            if character == '/' && chars.peek().is_some_and(|(_, c)| *c == '*') {
                chars.next();
                let mut closed = false;
                while let Some((at, c)) = chars.next() {
                    budget.scan(at)?;
                    if c == '*' && chars.peek().is_some_and(|(_, c)| *c == '/') {
                        chars.next();
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err("unterminated FGD comment".into());
                }
                continue;
            }
            let mut text = String::new();
            let quoted = character == '"';
            if quoted {
                let mut closed = false;
                while let Some((at, c)) = chars.next() {
                    budget.scan(at)?;
                    if c == '"' {
                        closed = true;
                        break;
                    }
                    if c == '\\' && chars.peek().is_some_and(|(_, c)| *c == '"') {
                        chars.next();
                        if text.len() >= MAX_FIELD_BYTES {
                            return Err("FGD field byte limit exceeded".into());
                        }
                        text.push('"');
                    } else {
                        if text.len() + c.len_utf8() > MAX_FIELD_BYTES {
                            return Err("FGD field byte limit exceeded".into());
                        }
                        text.push(c);
                    }
                }
                if !closed {
                    return Err(format!("unterminated FGD string at byte {offset}"));
                }
            } else {
                text.push(character);
                if !"()[]=:,+".contains(character) {
                    while let Some(&(at, c)) = chars.peek() {
                        budget.scan(at)?;
                        if c.is_whitespace()
                            || "()[]=:,+\"".contains(c)
                            || c == '/' && chars.clone().nth(1).is_some_and(|(_, c)| c == '/')
                        {
                            break;
                        }
                        if text.len() + c.len_utf8() > MAX_FIELD_BYTES {
                            return Err("FGD field byte limit exceeded".into());
                        }
                        text.push(c);
                        chars.next();
                    }
                }
            }
            if text.len() > MAX_FIELD_BYTES {
                return Err("FGD field byte limit exceeded".into());
            }
            budget.token()?;
            tokens.push(Token {
                text,
                offset,
                quoted,
            });
        }
        Ok(Self {
            source,
            tokens,
            index: 0,
            lines: std::iter::once(0)
                .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
                .collect(),
            budget,
        })
    }

    fn peek(&self) -> &str {
        self.tokens
            .get(self.index)
            .map_or("", |token| token.text.as_str())
    }

    fn take(&mut self, token: &str) -> bool {
        if self
            .tokens
            .get(self.index)
            .is_some_and(|item| !item.quoted && item.text == token)
        {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, token: &str) -> Result<(), String> {
        if self.take(token) {
            Ok(())
        } else {
            Err(self.error(&format!("expected {token:?}, got {:?}", self.peek())))
        }
    }

    fn error(&self, message: &str) -> String {
        format!("line {}: {message}", self.line(self.index))
    }

    fn line(&self, index: usize) -> usize {
        let offset = self
            .tokens
            .get(index)
            .map_or(self.source.len(), |token| token.offset);
        self.lines.partition_point(|line| *line <= offset)
    }

    fn atom(&mut self) -> Result<String, String> {
        self.budget.poll()?;
        let token = self
            .tokens
            .get(self.index)
            .ok_or_else(|| self.error("unexpected end of FGD"))?;
        if !token.quoted
            && ("()[]=:,+".contains(token.text.as_str()) || token.text.starts_with('@'))
        {
            return Err(self.error("expected a value"));
        }
        self.index += 1;
        Ok(token.text.clone())
    }

    fn text(&mut self) -> Result<String, String> {
        let mut text = self.atom()?;
        while self.take("+") {
            let part = self.atom()?;
            if text.len().saturating_add(part.len()) > MAX_FIELD_BYTES {
                return Err(self.error("FGD concatenated field byte limit exceeded"));
            }
            text += &part;
        }
        Ok(text)
    }

    fn optional_text(&mut self) -> Result<Option<String>, String> {
        if self
            .tokens
            .get(self.index)
            .is_none_or(|token| !token.quoted && matches!(token.text.as_str(), ":" | "=" | "]"))
        {
            Ok(None)
        } else {
            self.text().map(Some)
        }
    }

    fn parse(mut self) -> Result<Vec<Declaration>, String> {
        let mut declarations = Vec::new();
        while self.index < self.tokens.len() {
            self.budget.poll()?;
            let directive = self.peek().to_ascii_lowercase();
            self.index += 1;
            match directive.as_str() {
                "@include" => declarations.push(Declaration::Include(self.text()?)),
                "@mapsize" => {
                    let line = self.line(self.index - 1);
                    self.expect("(")?;
                    let first = self.map_coordinate()?;
                    self.expect(",")?;
                    let second = self.map_coordinate()?;
                    self.expect(")")?;
                    declarations.push(Declaration::MapSize(MapSize {
                        authored: [first, second],
                        bounds: [first.min(second), first.max(second)],
                        source: None,
                        line,
                    }));
                }
                "@extendclass" => {
                    let class = self.class(ClassKind::Base)?;
                    declarations.push(Declaration::Extend(class));
                }
                "@materialexclusion" => {
                    self.expect("[")?;
                    while !self.take("]") {
                        let line = self.line(self.index);
                        let prefix = self.metadata_name()?;
                        declarations.push(Declaration::MaterialExclusion(MaterialExclusion {
                            prefix,
                            source: None,
                            line,
                        }));
                    }
                }
                "@autovisgroup" => {
                    self.expect("=")?;
                    let parent = self.metadata_name()?;
                    self.expect("[")?;
                    while !self.take("]") {
                        let line = self.line(self.index);
                        let name = self.metadata_name()?;
                        self.expect("[")?;
                        let mut classes = Vec::new();
                        while !self.take("]") {
                            let class = self.metadata_name()?;
                            metadata::append_class(&mut classes, class, self.budget)?;
                        }
                        self.budget.metadata(&parent)?;
                        declarations.push(Declaration::AutoVisGroup(AutoVisGroup {
                            parent: parent.clone(),
                            name,
                            classes,
                            sources: vec![MetadataSource { source: None, line }],
                        }));
                    }
                }
                "@version" => {
                    let line = self.line(self.index - 1);
                    self.expect("(")?;
                    let value = self.integer("@version")?;
                    self.expect(")")?;
                    self.budget.metadata("")?;
                    declarations.push(Declaration::Version(VersionDeclaration {
                        value,
                        source: None,
                        line,
                    }));
                }
                "@baseclass" | "@pointclass" | "@solidclass" | "@npcclass" | "@filterclass"
                | "@keyframeclass" | "@moveclass" => {
                    let kind = match directive.as_str() {
                        "@baseclass" => ClassKind::Base,
                        "@solidclass" => ClassKind::Solid,
                        _ => ClassKind::Point,
                    };
                    declarations.push(Declaration::Class(self.class(kind)?));
                }
                _ if directive.starts_with('@') => {
                    return Err(format!(
                        "line {}: unsupported FGD directive {directive}",
                        self.line(self.index - 1)
                    ));
                }
                _ => return Err(self.error("expected an FGD directive")),
            }
        }
        Ok(declarations)
    }

    fn map_coordinate(&mut self) -> Result<i32, String> {
        self.integer("@mapsize")
    }

    fn integer(&mut self, directive: &str) -> Result<i32, String> {
        let token = self
            .tokens
            .get(self.index)
            .ok_or_else(|| self.error(&format!("expected a signed 32-bit {directive} integer")))?;
        let digits = token.text.strip_prefix('-').unwrap_or(&token.text);
        if token.quoted || digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(self.error(&format!("expected a signed 32-bit {directive} integer")));
        }
        let coordinate = token
            .text
            .parse()
            .map_err(|_| self.error(&format!("{directive} integer exceeds signed 32-bit range")))?;
        self.index += 1;
        Ok(coordinate)
    }

    fn metadata_name(&mut self) -> Result<String, String> {
        let text = self.text()?;
        if text.is_empty()
            || text.trim() != text
            || text.chars().any(char::is_control)
            || text.len() > MAX_METADATA_NAME_BYTES
        {
            return Err(self.error(&format!(
                "FGD metadata names require 1..={MAX_METADATA_NAME_BYTES} bytes without control characters or surrounding whitespace"
            )));
        }
        self.budget.metadata(&text)?;
        Ok(text)
    }

    fn class(&mut self, kind: ClassKind) -> Result<Class, String> {
        self.budget.class()?;
        let mut helpers = Vec::new();
        let mut bases = Vec::new();
        while !self.take("=") {
            let name = self.atom()?.to_ascii_lowercase();
            let mut arguments = Vec::new();
            if self.take("(") {
                while !self.take(")") {
                    self.budget.poll()?;
                    if !self.take(",") {
                        arguments.push(self.atom()?);
                    }
                }
            } else if name == "base" {
                return Err(self.error("base requires parenthesized class names"));
            }
            if name == "base" {
                bases.extend(arguments);
            } else {
                helpers.push(Helper { name, arguments });
            }
        }
        let name = self.atom()?;
        let description = if self.take(":") {
            self.text()?.replace("\\n", "\n")
        } else {
            String::new()
        };
        self.expect("[")?;
        let mut class = Class {
            name,
            kind,
            description,
            bases,
            helpers,
            properties: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
        };
        while !self.take("]") {
            let mut name = self.atom()?;
            let io = if matches!(name.to_ascii_lowercase().as_str(), "input" | "output") {
                let io = name.to_ascii_lowercase();
                name = self.atom()?;
                Some(io)
            } else {
                None
            };
            self.expect("(")?;
            let kind = self.atom()?.to_ascii_lowercase();
            self.expect(")")?;
            let mut read_only = false;
            while matches!(
                self.peek().to_ascii_lowercase().as_str(),
                "readonly" | "report"
            ) {
                self.budget.poll()?;
                read_only |= self.peek().eq_ignore_ascii_case("readonly");
                self.index += 1;
            }
            let mut fields = Vec::new();
            while self.take(":") {
                self.budget.poll()?;
                fields.push(self.optional_text()?);
            }
            if let Some(io) = io {
                let member = Io {
                    name,
                    kind,
                    description: fields
                        .first()
                        .cloned()
                        .flatten()
                        .unwrap_or_default()
                        .replace("\\n", "\n"),
                };
                if io == "input" {
                    class.inputs.push(member);
                } else {
                    class.outputs.push(member);
                }
                continue;
            }
            let mut choices = Vec::new();
            if self.take("=") {
                self.expect("[")?;
                while !self.take("]") {
                    let value = self.text()?;
                    if kind == "flags" && value.parse::<u64>().is_err() {
                        return Err(self.error(&format!(
                            "{}.{} flag choice must be an unsigned integer, got {value:?}",
                            class.name, name
                        )));
                    }
                    self.expect(":")?;
                    let label = self.text()?;
                    let selected = if !self.take(":") {
                        false
                    } else if kind == "flags" {
                        let line = self.line(self.index);
                        let selector = self.text().map_err(|error| {
                            format!("{}.{name} flag selector: {error}", class.name)
                        })?;
                        selector.parse::<i32>().map_err(|_| {
                            format!(
                                "line {line}: {}.{name} flag selector must be a signed 32-bit integer, got {selector:?}",
                                class.name
                            )
                        })? != 0
                    } else {
                        self.text()? == "1"
                    };
                    choices.push(Choice {
                        value,
                        label,
                        selected,
                    });
                }
            }
            class.properties.push(Property {
                label: fields
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| name.clone()),
                default: fields.get(1).cloned().flatten(),
                description: fields
                    .get(2)
                    .cloned()
                    .flatten()
                    .unwrap_or_default()
                    .replace("\\n", "\n"),
                name,
                kind,
                choices,
                read_only,
            });
        }
        Ok(class)
    }
}
