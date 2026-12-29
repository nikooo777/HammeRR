//! Valve Material Type (VMT) files: a shader name plus parameters.

mod texture_transform;
pub use texture_transform::{
    DuplicateOperations, TransformError, texture_transform, texture_transform_matrix,
};

mod compile;
pub use compile::CompileSemantics;

use std::{collections::BTreeSet, io};

use crate::gamefs::{GameFs, asset_relative, normalize};
use crate::keyvalues::{self, Node, Value};

/// Maximum number of Patch include edges followed from a root material.
pub const MAX_PATCH_DEPTH: usize = 8;
pub const DEFAULT_DETAIL_SCALE: f32 = 4.0;
pub const DEFAULT_ALPHA_TEST_REFERENCE: f64 = 0.7;
pub const DEFAULT_ALPHA_TEST_REFERENCE_BYTE: u8 =
    (DEFAULT_ALPHA_TEST_REFERENCE as f32 * u8::MAX as f32) as u8;
const MAX_MATERIAL_DEPTH: usize = 64;
const MAX_MATERIAL_NODES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Syntax(#[from] keyvalues::ParseError),
    #[error("material has no shader block")]
    NoShader,
    #[error("patch material includes {0:?}, which doesn't exist")]
    MissingInclude(String),
    #[error("patch materials nest too deeply")]
    PatchTooDeep,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    /// Shader name, lowercase (`lightmappedgeneric`, `unlitgeneric`, ...).
    pub shader: String,
    /// Top-level parameters with lowercase keys, in file order.
    pub params: Vec<(String, String)>,
    /// Nested blocks such as `proxies` or DirectX-level fallbacks.
    pub blocks: Vec<Node>,
}

pub struct MaterialSource {
    pub path: String,
    pub nodes: Vec<Node>,
}

#[derive(Default)]
struct PatchEdits<'a> {
    insert: Vec<Node>,
    replace: Vec<Node>,
    sources: Option<&'a mut Vec<MaterialSource>>,
}

impl Material {
    /// Parses a VMT that isn't a `patch`; use [`Material::load`] to resolve
    /// patches through the filesystem.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let nodes = keyvalues::parse_lenient_bounded(
            strip_bom(text),
            MAX_MATERIAL_DEPTH,
            MAX_MATERIAL_NODES,
        )?;
        let (shader, children) = shader_block(&nodes)?;
        Ok(Self::from_shader(shader, children))
    }

    fn from_shader(shader: String, children: &[Node]) -> Self {
        let mut material = Self {
            shader,
            params: Vec::new(),
            blocks: Vec::new(),
        };
        material.apply(children, false);
        material
    }

    /// Loads `materials/<name>.vmt`, following `patch` includes.
    pub fn load(fs: &GameFs, name: &str) -> Result<Option<Self>, Error> {
        Self::load_limited(fs, name, usize::MAX)
    }

    pub fn load_limited(fs: &GameFs, name: &str, maximum: usize) -> Result<Option<Self>, Error> {
        Self::load_with_reader(&material_path(name), &mut |path| {
            fs.read_limited(path, maximum)
        })
    }

    /// Loads a game-relative VMT path and its Patch includes through the reader.
    /// Sections accumulate outer to inner; all inserts apply before replacements.
    pub fn load_with_reader(
        path: &str,
        read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
    ) -> Result<Option<Self>, Error> {
        Self::load_with_sources(path, read, None)
    }

    pub fn load_with_sources(
        path: &str,
        read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
        sources: Option<&mut Vec<MaterialSource>>,
    ) -> Result<Option<Self>, Error> {
        let mut edits = PatchEdits {
            sources,
            ..Default::default()
        };
        let Some(mut material) = Self::load_depth(&asset_relative(path)?, 0, read, &mut edits)?
        else {
            return Ok(None);
        };
        material.apply(&edits.insert, false);
        material.apply(&edits.replace, true);
        Ok(Some(material))
    }

    fn load_depth(
        path: &str,
        depth: usize,
        read: &mut dyn FnMut(&str) -> io::Result<Option<Vec<u8>>>,
        edits: &mut PatchEdits<'_>,
    ) -> Result<Option<Self>, Error> {
        if depth > MAX_PATCH_DEPTH {
            return Err(Error::PatchTooDeep);
        }
        let include = {
            let Some(bytes) = read(path)? else {
                return Ok(None);
            };
            let text = String::from_utf8_lossy(&bytes);
            let nodes = keyvalues::parse_lenient_bounded(
                strip_bom(&text),
                MAX_MATERIAL_DEPTH,
                MAX_MATERIAL_NODES,
            )?;
            let nodes = if let Some(sources) = edits.sources.as_deref_mut() {
                let index = sources.len();
                sources.push(MaterialSource {
                    path: path.to_owned(),
                    nodes,
                });
                &sources[index].nodes
            } else {
                &nodes
            };
            let (shader, children) = shader_block(nodes)?;
            if shader != "patch" {
                return Ok(Some(Self::from_shader(shader, children)));
            }
            let include = children
                .iter()
                .find(|n| n.key.eq_ignore_ascii_case("include"))
                .and_then(Node::as_str)
                .ok_or(Error::NoShader)?;
            for (section, destination) in [
                ("insert", &mut edits.insert),
                ("replace", &mut edits.replace),
            ] {
                if let Some(children) = children
                    .iter()
                    .find(|node| node.key.eq_ignore_ascii_case(section))
                    .and_then(Node::children)
                {
                    destination.extend_from_slice(children);
                }
            }
            include.to_owned()
        };
        let base = Self::load_depth(&asset_relative(&include)?, depth + 1, read, edits)?
            .ok_or(Error::MissingInclude(include))?;
        Ok(Some(base))
    }

    fn apply(&mut self, children: &[Node], only_existing: bool) {
        for node in children {
            match &node.value {
                Value::String(v) => {
                    let key = node.key.to_ascii_lowercase();
                    match self.params.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, existing)) => *existing = v.clone(),
                        None if !only_existing => self.params.push((key, v.clone())),
                        None => {}
                    }
                }
                Value::Block(_) => self.blocks.push(node.clone()),
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    pub fn alpha_test_reference(&self) -> Result<f64, String> {
        let reference = self.get("$alphatestreference").map_or(Ok(0.0), |value| {
            value
                .trim()
                .parse::<f64>()
                .map_err(|_| "invalid $alphatestreference")
        })?;
        if !reference.is_finite() || !(0.0..=1.0).contains(&reference) {
            return Err("$alphatestreference must be finite and between zero and one".into());
        }
        let reference = reference as f32;
        if reference.is_subnormal() {
            return Err("Positive subnormal float32 $alphatestreference is unsupported".into());
        }
        Ok(f64::from(if reference == 0.0 {
            DEFAULT_ALPHA_TEST_REFERENCE as f32
        } else {
            reference
        }))
    }

    pub fn alpha_test_reference_byte(&self) -> Result<u8, String> {
        Ok((self.alpha_test_reference()? as f32 * f32::from(u8::MAX)).trunc() as u8)
    }

    fn flag(&self, key: &str) -> bool {
        self.get(key)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .is_some_and(|v| v != 0.0)
    }

    pub fn compile_flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|value| {
            let value = value.trim();
            value == "1" || value.eq_ignore_ascii_case("true")
        })
    }

    pub fn is_origin(&self) -> bool {
        self.compile_semantics().contents & crate::bsp::contents::ORIGIN != 0
    }

    pub fn compile_semantics(&self) -> CompileSemantics {
        CompileSemantics::from_material(self)
    }

    pub fn primary_base_texture_key(&self) -> Result<Option<&'static str>, String> {
        let base = self.get("$basetexture");
        if !compile::is_lightmapped_shader(&self.shader) {
            return Ok(base.map(|_| "$basetexture"));
        }
        let (Some(base), Some(bump), Some(albedo)) =
            (base, self.get("$bumpmap"), self.get("$albedo"))
        else {
            return Ok(base.map(|_| "$basetexture"));
        };
        match self.get("$nodiffusebumplighting").map(str::trim) {
            Some("1") => return Ok(Some("$basetexture")),
            None | Some("0") => {}
            Some(_) => {
                return Err(
                    "Active $albedo selection requires $nodiffusebumplighting literal 0 or 1"
                        .into(),
                );
            }
        }
        for (key, value) in [
            ("$basetexture", base),
            ("$bumpmap", bump),
            ("$albedo", albedo),
        ] {
            if value.trim().is_empty() {
                return Err(format!(
                    "Active $albedo selection requires a nonblank {key} declaration"
                ));
            }
        }
        asset_relative(albedo.trim())
            .map_err(|error| format!("Selected $albedo texture path: {error}"))?;
        Ok(Some("$albedo"))
    }

    pub fn primary_base_texture(&self) -> Result<Option<&str>, String> {
        Ok(self
            .primary_base_texture_key()?
            .and_then(|key| self.get(key)))
    }

    /// Editor display candidates: intentional tool override, then effective base.
    pub fn editor_textures(&self) -> Result<Vec<String>, String> {
        Ok([self.get("%tooltexture"), self.primary_base_texture()?]
            .into_iter()
            .flatten()
            .filter(|v| !v.trim().is_empty())
            .map(texture_path)
            .collect())
    }

    pub fn translucent(&self) -> bool {
        self.flag("$translucent")
    }

    pub fn alpha_test(&self) -> bool {
        self.flag("$alphatest")
    }

    /// Whether this is an editor-only surface that is invisible in game
    /// (clip, trigger, nodraw, skybox, ...). Water and other visible
    /// `%compile*` materials are not tools.
    pub fn is_tool(&self) -> bool {
        let semantics = self.compile_semantics();
        !semantics.draws
            || semantics.surface & crate::bsp::surf::SKY != 0
            || self.shader == "sky"
            || self.compile_flag("%compileinvisible")
            || self.compile_flag("%compileblocklight")
    }
}

pub fn static_material_raw(path: &str, bytes: &[u8], shaders: &[&str]) -> io::Result<bool> {
    let invalid =
        |message: &str| io::Error::new(io::ErrorKind::InvalidData, format!("{path}: {message}"));
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("material must be UTF-8"))?;
    let text = strip_bom(text);
    let nodes = keyvalues::parse_static_material_bounded(text, 3, MAX_MATERIAL_NODES)
        .map_err(io::Error::other)?;
    let [root] = nodes.as_slice() else {
        return Err(invalid("requires one material root"));
    };
    let children = root
        .children()
        .ok_or_else(|| invalid("requires a shader block"))?;
    let patch = root.key.eq_ignore_ascii_case("patch");
    if !patch
        && !shaders
            .iter()
            .any(|shader| root.key.eq_ignore_ascii_case(shader))
    {
        return Err(invalid("requires an admitted static shader or Patch"));
    }
    fn scalars(nodes: &[Node]) -> bool {
        let mut seen = BTreeSet::new();
        nodes
            .iter()
            .all(|node| node.as_str().is_some() && seen.insert(node.key.to_ascii_lowercase()))
    }
    if patch {
        let mut seen = BTreeSet::new();
        for node in children {
            let key = node.key.to_ascii_lowercase();
            if !seen.insert(key.clone())
                || match key.as_str() {
                    "include" => node.as_str().is_none(),
                    "insert" | "replace" => node.children().is_none_or(|nodes| !scalars(nodes)),
                    _ => true,
                }
            {
                return Err(invalid(
                    "requires an unambiguous scalar Patch include/edit chain",
                ));
            }
        }
    } else if !scalars(children) {
        return Err(invalid(
            "conditional/animated blocks and duplicate material fields are unsupported",
        ));
    }
    let parsed = Material::parse(text).map_err(io::Error::other)?;
    let mut raw_params = children
        .iter()
        .filter_map(|node| node.as_str().map(|value| (&node.key, value)));
    let params_agree = parsed.params.iter().all(|(key, value)| {
        raw_params.next().is_some_and(|(raw_key, raw_value)| {
            raw_key.eq_ignore_ascii_case(key) && raw_value == value.as_str()
        })
    }) && raw_params.next().is_none();
    if parsed.shader != root.key.to_ascii_lowercase()
        || !params_agree
        || !children
            .iter()
            .filter(|node| node.children().is_some())
            .eq(parsed.blocks.iter())
    {
        return Err(invalid("raw and resolved material parsers disagree"));
    }
    Ok(!patch)
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

fn shader_block(nodes: &[Node]) -> Result<(String, &[Node]), Error> {
    nodes
        .iter()
        .find_map(|n| Some((n.key.to_ascii_lowercase(), n.children()?)))
        .ok_or(Error::NoShader)
}

/// `de_cbble/CobbleRoad01` -> `materials/de_cbble/cobbleroad01.vmt`.
pub fn material_path(name: &str) -> String {
    asset_path(name, "vmt")
}

/// `de_cbble\cobbleroad01` -> `materials/de_cbble/cobbleroad01.vtf`.
pub fn texture_path(name: &str) -> String {
    asset_path(name, "vtf")
}

pub fn cubemap_path(reference: &str, hdr: bool) -> io::Result<String> {
    cubemap_path_if_supported(reference, hdr)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cubemap name exceeds the 259-byte native path limit",
        )
    })
}

pub fn cubemap_path_if_supported(reference: &str, hdr: bool) -> io::Result<Option<String>> {
    let name = asset_relative(reference)?;
    if name.is_empty()
        || name.starts_with("materials/")
        || name.starts_with('_')
        || name == "env_cubemap"
        || name
            .rsplit('/')
            .next()
            .is_none_or(|file| file.contains('.') || file.starts_with("_rt_"))
        || !reference.is_ascii()
        || reference.trim() != reference
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Expected a logical cubemap name without a prefix, extension or runtime target: {reference:?}"
            ),
        ));
    }
    let suffix = if hdr { ".hdr" } else { "" };
    let path = format!("materials/{name}{suffix}.vtf");
    Ok((path.len() <= 259 && reference.len() + suffix.len() <= 259).then_some(path))
}

fn asset_path(name: &str, extension: &str) -> String {
    let mut path = normalize(name.trim());
    if !path.starts_with("materials/") {
        path.insert_str(0, "materials/");
    }
    let suffix = format!(".{extension}");
    if !path.ends_with(&suffix) {
        path.push_str(&suffix);
    }
    path
}
