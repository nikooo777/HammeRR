use std::collections::{BTreeMap, BTreeSet};
use std::io;

use source_formats::gamefs::asset_relative;
use source_formats::vtf::{ImageFormat, Vtf};

use super::raw::{self, Parameter};
use super::{
    DEFAULT_NORMAL_MAP, DependencyRole, GenericLiquid, MAX_ASSETS, MAX_DEPTH, MAX_EDGES,
    MAX_MATERIAL_BYTES, MAX_MATERIAL_READS, MAX_MATERIAL_TOTAL_BYTES, MAX_SOURCE_BYTES,
    MAX_TEXTURE_AXIS, MAX_TEXTURE_BYTES, is_water_shader, material_dependency,
};
use crate::Control;

const MAX_NATIVE_NAME_BYTES: usize = 259;
const ENVMAP_FLAG: u32 = 0x4000;
const HDR_CHECK_BYTES: usize = 32 * 1024;

pub(crate) struct StaticWaterClosure {
    pub paths: BTreeSet<String>,
    pub runtime_materials: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct GeneratedLiquidAssets {
    pub materials: BTreeSet<String>,
    pub cubemaps: BTreeSet<String>,
}

#[derive(Clone)]
struct Resolved {
    shader: String,
    parameters: BTreeMap<String, Parameter>,
    declarations: Vec<(String, Parameter)>,
    edited: BTreeSet<String>,
    repeated_edit: bool,
}

impl Resolved {
    fn get(&self, key: &str) -> Option<&str> {
        self.parameters
            .get(key)
            .map(|parameter| parameter.value.as_str())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextureRole {
    Image,
    EditorImage,
    Cubemap { hdr: bool },
}

impl TextureRole {
    fn image(key: &str) -> Self {
        if key == "%tooltexture" {
            Self::EditorImage
        } else {
            Self::Image
        }
    }
}

#[derive(Clone, Copy)]
struct TextureLayout {
    version: (u32, u32),
    width: u32,
    height: u32,
    mips: u8,
    flags: u32,
    cube: bool,
    faces: u8,
    first_frame: u16,
    format: ImageFormat,
}

struct Graph<'a, F> {
    read: &'a mut F,
    control: &'a Control,
    paths: BTreeSet<String>,
    resolved: BTreeMap<String, Resolved>,
    textures: BTreeMap<String, TextureLayout>,
    resolving: BTreeSet<String>,
    walking: BTreeSet<String>,
    completed: BTreeSet<String>,
    material_reads: usize,
    material_bytes: usize,
    source_bytes: usize,
    edges: usize,
    generated: &'a GeneratedLiquidAssets,
    runtime_materials: BTreeSet<String>,
    retain_declarations: bool,
}

pub(crate) fn canonical_material_path(path: &str) -> io::Result<()> {
    canonical_path(path)?;
    if !path.starts_with("materials/") || !path.ends_with(".vmt") || path == "materials/.vmt" {
        return Err(invalid("Water material path must be materials/*.vmt"));
    }
    Ok(())
}

fn canonical_path(path: &str) -> io::Result<()> {
    if path.is_empty()
        || path.len() > MAX_NATIVE_NAME_BYTES
        || !path.is_ascii()
        || path.bytes().any(|byte| byte <= b' ' || byte == 127)
        || asset_relative(path)? != path
        || path.contains(['[', ']', '"', '{', '}'])
    {
        return Err(invalid(
            "Water assets require canonical lowercase ASCII paths of at most 259 bytes",
        ));
    }
    Ok(())
}

fn logical_path(reference: &str, material: bool) -> io::Result<String> {
    canonical_path(reference)?;
    if reference.starts_with("materials/")
        || reference
            .rsplit('/')
            .next()
            .is_none_or(|name| name.contains('.'))
        || reference.starts_with('_')
        || reference.eq_ignore_ascii_case("env_cubemap")
    {
        return Err(invalid(
            "Water dependencies require logical paths without materials/ or a terminal extension; runtime env_cubemap is unsupported",
        ));
    }
    let extension = if material { ".vmt" } else { ".vtf" };
    let path = format!("materials/{reference}{extension}");
    canonical_path(&path)?;
    Ok(path)
}

pub(crate) fn logical_material_path(reference: &str) -> io::Result<String> {
    logical_path(reference, true)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(crate) fn collect_water_closure<F>(
    root: &str,
    control: &Control,
    generated: &GeneratedLiquidAssets,
    read: &mut F,
) -> io::Result<StaticWaterClosure>
where
    F: FnMut(&str, bool, usize) -> io::Result<Vec<u8>>,
{
    canonical_material_path(root)?;
    let mut graph = Graph {
        read,
        control,
        paths: BTreeSet::new(),
        resolved: BTreeMap::new(),
        textures: BTreeMap::new(),
        resolving: BTreeSet::new(),
        walking: BTreeSet::new(),
        completed: BTreeSet::new(),
        material_reads: 0,
        material_bytes: 0,
        source_bytes: 0,
        edges: 0,
        generated,
        runtime_materials: BTreeSet::new(),
        retain_declarations: false,
    };
    graph.walk(root, 0)?;
    Ok(StaticWaterClosure {
        paths: graph.paths,
        runtime_materials: graph.runtime_materials,
    })
}

impl<F> Graph<'_, F>
where
    F: FnMut(&str, bool, usize) -> io::Result<Vec<u8>>,
{
    fn checkpoint(&self) -> io::Result<()> {
        self.control.checkpoint().map_err(io::Error::other)
    }

    fn edge(&mut self) -> io::Result<()> {
        self.checkpoint()?;
        if self.edges >= MAX_EDGES {
            return Err(invalid("Water closure exceeds 128 dependency edges"));
        }
        self.edges += 1;
        Ok(())
    }

    fn read(&mut self, path: &str, material: bool) -> io::Result<Vec<u8>> {
        self.checkpoint()?;
        if self.paths.len() >= MAX_ASSETS {
            return Err(invalid("Water closure exceeds 64 source assets"));
        }
        let mut maximum = MAX_TEXTURE_BYTES.min(MAX_SOURCE_BYTES.saturating_sub(self.source_bytes));
        if material {
            if self.material_reads >= MAX_MATERIAL_READS {
                return Err(invalid("Water closure exceeds nine material reads"));
            }
            maximum = maximum
                .min(MAX_MATERIAL_BYTES)
                .min(MAX_MATERIAL_TOTAL_BYTES.saturating_sub(self.material_bytes));
        }
        if maximum == 0 {
            return Err(invalid(
                "Water closure exceeds its material or source byte budget",
            ));
        }
        let bytes = (self.read)(path, material, maximum)?;
        if bytes.len() > maximum {
            return Err(invalid(format!(
                "Water source exceeds its byte budget: {path}"
            )));
        }
        self.source_bytes += bytes.len();
        if material {
            self.material_reads += 1;
            self.material_bytes += bytes.len();
        }
        self.paths.insert(path.into());
        Ok(bytes)
    }

    fn resolve(&mut self, path: &str, depth: usize) -> io::Result<Resolved> {
        self.checkpoint()?;
        if depth > MAX_DEPTH {
            return Err(invalid("Water material/Patch depth exceeds eight"));
        }
        if self.resolving.contains(path) {
            return Err(invalid(format!("Cyclic Water Patch include: {path}")));
        }
        if let Some(resolved) = self.resolved.get(path) {
            return Ok(resolved.clone());
        }
        self.resolving.insert(path.into());
        let bytes = self.read(path, true)?;
        let raw = raw::parse_for_packing(&bytes).map_err(|failure| {
            invalid(format!(
                "Unsupported Water material {path}: {} ({})",
                failure.message, failure.code
            ))
        })?;
        let resolved = if let Some(include) = raw.include {
            canonical_material_path(&include.value)?;
            self.edge()?;
            let mut resolved = self.resolve(&include.value, depth + 1)?;
            for (replace, values) in raw.edits {
                for (key, value) in values {
                    let existing = resolved.parameters.get(&key);
                    if replace && existing.is_none()
                        || !replace && existing.is_some_and(|old| old.value != value.value)
                    {
                        return Err(invalid(format!(
                            "Conflicting Water Patch edit in {path}: {}",
                            value.key
                        )));
                    }
                    resolved.declarations.push((key.clone(), value.clone()));
                    resolved.repeated_edit |= !resolved.edited.insert(key.clone());
                    resolved.parameters.insert(key, value);
                }
            }
            resolved
        } else {
            Resolved {
                shader: raw.shader,
                declarations: raw.parameters.clone().into_iter().collect(),
                parameters: raw.parameters,
                edited: BTreeSet::new(),
                repeated_edit: false,
            }
        };
        self.resolving.remove(path);
        self.resolved.insert(path.into(), resolved.clone());
        Ok(resolved)
    }

    fn walk(&mut self, path: &str, depth: usize) -> io::Result<()> {
        self.checkpoint()?;
        if depth > MAX_DEPTH {
            return Err(invalid("Water material dependency depth exceeds eight"));
        }
        if self.walking.contains(path) {
            return Err(invalid(format!("Cyclic Water material dependency: {path}")));
        }
        if self.completed.contains(path) {
            return Ok(());
        }
        let resolved = self.resolve(path, depth)?;
        if !is_water_shader(&resolved.shader) {
            if depth != 0 {
                return Err(invalid(format!(
                    "Water dependency uses unsupported shader {}: {path}",
                    resolved.shader
                )));
            }
            return self.generic_pair(path, &resolved);
        }
        if let Some((key, _)) = resolved
            .declarations
            .iter()
            .find(|(key, _)| !raw::supported_water_key(key))
        {
            return Err(invalid(format!(
                "Unsupported Water declaration {key}: {path}"
            )));
        }
        let runtime = resolved
            .parameters
            .get("$envmap")
            .is_some_and(|parameter| parameter.value.eq_ignore_ascii_case("env_cubemap"));
        if runtime {
            if depth != 0 {
                return Err(invalid(format!(
                    "Runtime Water dependency has no supported bound surface; use explicit named static LDR/HDR envmaps below the root: {path}"
                )));
            }
            if !self.generated.materials.contains(path) {
                return Err(invalid(format!(
                    "Water runtime env_cubemap requires Generate reflections with Direct LDR + HDR and a bound generated material; otherwise use an explicit static $envmap: {path}"
                )));
            }
            if resolved.repeated_edit {
                return Err(invalid(format!(
                    "Runtime Water Patch chains cannot edit the same key in multiple materials: {path}"
                )));
            }
            if resolved
                .parameters
                .get("$envmapframe")
                .is_some_and(|parameter| {
                    !parameter
                        .value
                        .trim()
                        .parse::<i32>()
                        .is_ok_and(|frame| frame == 0)
                })
            {
                return Err(invalid(format!(
                    "Runtime Water requires integer $envmapframe 0 or absent: {path}"
                )));
            }
        }
        self.retain_declarations |= runtime;
        self.walking.insert(path.into());
        for (key, default) in [
            ("$normalmap", Some(DEFAULT_NORMAL_MAP)),
            ("$basetexture", None),
            ("$reflecttexture", Some("_rt_WaterReflection")),
            ("$refracttexture", Some("_rt_WaterRefraction")),
            ("$envmap", Some("env_cubemap")),
            ("%tooltexture", None),
            ("$bottommaterial", None),
            ("$underwateroverlay", None),
        ] {
            let Some(reference) = resolved
                .parameters
                .get(key)
                .map(|value| value.value.as_str())
                .or(default)
            else {
                continue;
            };
            self.water_dependency(path, key, reference, depth, runtime)?;
            if self.retain_declarations {
                let mut seen = BTreeSet::from([reference]);
                for (_, parameter) in resolved
                    .declarations
                    .iter()
                    .filter(|(name, _)| name.as_str() == key)
                {
                    if seen.insert(parameter.value.as_str()) {
                        self.water_dependency(path, key, &parameter.value, depth, runtime)?;
                    }
                }
            }
        }
        self.walking.remove(path);
        self.completed.insert(path.into());
        Ok(())
    }

    fn water_dependency(
        &mut self,
        path: &str,
        key: &str,
        reference: &str,
        depth: usize,
        runtime: bool,
    ) -> io::Result<()> {
        self.edge()?;
        if key == "$envmap" && reference.eq_ignore_ascii_case("env_cubemap") {
            if !runtime {
                return Err(invalid(format!(
                    "Portable Water requires an explicit static $envmap in every reachable Water material: {path}"
                )));
            }
            self.runtime_materials.insert(path.into());
            return Ok(());
        }
        match material_dependency(key, reference) {
            Some(DependencyRole::CompilerMaterial | DependencyRole::RuntimeMaterial) => {
                self.walk(&logical_path(reference, true)?, depth + 1)?;
            }
            Some(DependencyRole::CubemapTexture) => self.cubemap_pair(reference)?,
            Some(_) => {
                self.texture(&logical_path(reference, false)?, TextureRole::image(key))?;
            }
            None => {}
        }
        Ok(())
    }

    fn generic_pair(&mut self, path: &str, top: &Resolved) -> io::Result<()> {
        let kind = match (
            top.get("%compileslime").map(str::trim),
            top.get("%compilewater").map(str::trim),
        ) {
            (Some("1"), None) => GenericLiquid::Slime,
            (None, Some("1")) => GenericLiquid::Water,
            _ => {
                return Err(invalid(format!(
                    "Generic liquid packing requires either %compileslime 1 or %compilewater 1: {path}"
                )));
            }
        };
        let name = path
            .strip_prefix("materials/")
            .unwrap()
            .strip_suffix(".vmt")
            .unwrap();
        let get = |key: &str| top.get(key);
        let standalone = get("$bottommaterial").is_none_or(|value| {
            kind == GenericLiquid::Water
                && super::native_self_bottom(name, "$bottommaterial", value)
        });
        if standalone {
            kind.standalone(name, get)
        } else {
            kind.top(name, get).map(|_| ())
        }
        .map_err(|error| invalid(format!("Liquid surface {path}: {error}")))?;
        self.generic_assets(path, top, kind, true)?;
        let mut seen = BTreeSet::new();
        for (_, param) in top
            .declarations
            .iter()
            .filter(|(key, _)| key == "$bottommaterial")
        {
            self.edge()?;
            let name = param.value.to_ascii_lowercase();
            let target = logical_material_path(&name)?;
            if target == path || !seen.insert(target.clone()) {
                continue;
            }
            if let Some(material) = self.resolved.get(&target)
                && material
                    .get("$bottommaterial")
                    .is_some_and(|value| super::native_self_bottom(&name, "$bottommaterial", value))
                && get("$bottommaterial").is_none_or(|value| !value.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            let below = self.resolve(&target, 1)?;
            kind.bottom(|key| below.get(key)).map_err(|error| {
                invalid(format!(
                    "Below-water material {target} required by {path}: {error}"
                ))
            })?;
            self.generic_assets(&target, &below, kind, false)?;
        }
        Ok(())
    }

    fn generic_assets(
        &mut self,
        path: &str,
        resolved: &Resolved,
        kind: GenericLiquid,
        surface: bool,
    ) -> io::Result<()> {
        if !matches!(
            resolved.shader.as_str(),
            "lightmappedgeneric" | "unlitgeneric"
        ) {
            return Err(invalid(format!(
                "Liquid packing uses unsupported shader {}: {path}",
                resolved.shader
            )));
        }
        if resolved.repeated_edit {
            return Err(invalid(format!(
                "Generic liquid Patch chains cannot edit the same key in multiple materials: {path}"
            )));
        }
        for (key, _) in &resolved.declarations {
            if !raw::supported_generic_key(key) {
                return Err(invalid(format!(
                    "Unsupported generic liquid declaration {key}; effects and other resources are outside the packing subset: {path}"
                )));
            }
        }
        let get = |key: &str| resolved.get(key);
        if let Some(value) = get("%compilenodraw")
            && !(kind == GenericLiquid::Water
                && surface
                && value.trim() == "1"
                && get("$bottommaterial").is_none())
        {
            return Err(invalid(format!(
                "Use %compilenodraw 1 only on standalone water without a bottom material: {path}"
            )));
        }
        let detail = crate::materials::detail::validate_blend(get, 1)
            .map_err(|error| invalid(format!("Generic liquid {path}: {error}")))?;
        if !detail && (get("$detailframe").is_some() || get("$detailtint").is_some()) {
            return Err(invalid(format!(
                "Generic liquid detail controls require $detail: {path}"
            )));
        }
        if get("$detailtint").is_some() && resolved.shader != "lightmappedgeneric" {
            return Err(invalid(format!(
                "Generic liquid $detailtint requires LightmappedGeneric: {path}"
            )));
        }
        if get("$detailscale").is_some_and(|value| {
            !value
                .trim()
                .parse::<f32>()
                .is_ok_and(|scale| (1.0 / 1024.0..=1024.0).contains(&scale))
        }) {
            return Err(invalid(format!(
                "Generic liquid $detailscale must be from 1/1024 to 1024: {path}"
            )));
        }
        for key in ["$envmapframe", "$detailframe"] {
            if get(key).is_some_and(|value| value.trim().parse::<i32>() != Ok(0)) {
                return Err(invalid(format!(
                    "Generic liquid requires integer {key} 0 or absent: {path}"
                )));
            }
        }
        if get("$basetexture").is_none() {
            return Err(invalid(format!(
                "Generic liquid packing requires an explicit $basetexture: {path}"
            )));
        }
        kind.opacity(path, get).map_err(invalid)?;
        for key in ["%notooltexture", "$nofog", "$fogenable"] {
            if get(key).is_some_and(|value| !matches!(value.trim(), "0" | "1")) {
                return Err(invalid(format!(
                    "Generic liquid requires {key} 0 or 1: {path}"
                )));
            }
        }
        for key in ["$fogstart", "$fogend"] {
            if get(key).is_some_and(|value| !value.trim().parse::<f32>().is_ok_and(f32::is_finite))
            {
                return Err(invalid(format!(
                    "Generic liquid requires finite {key}: {path}"
                )));
            }
        }
        if let Some(value) = get("$fogcolor") {
            crate::materials::fog_color(value)
                .map_err(|error| invalid(format!("Generic liquid {path}: {error}")))?;
        }
        for key in ["$reflectivity", "$color", "$color2", "$detailtint"] {
            if let Some(value) = get(key) {
                crate::materials::parse_unit_rgb(key, value)
                    .map_err(|error| invalid(format!("Generic liquid {path}: {error}")))?;
            }
        }
        for key in ["$basetexturetransform", "$bumptransform"] {
            source_formats::vmt::texture_transform_matrix(
                get(key),
                source_formats::vmt::DuplicateOperations::Reject,
            )
            .map_err(|error| {
                invalid(format!(
                    "Unsupported generic liquid {key}: {path}: {error:?}"
                ))
            })?;
        }
        for (key, parameter) in &resolved.declarations {
            if key == "$envmap" {
                self.edge()?;
                if parameter.value.eq_ignore_ascii_case("env_cubemap") {
                    if !surface || !self.generated.materials.contains(path) {
                        return Err(invalid(format!(
                            "Generic liquid runtime env_cubemap requires Generate reflections with Direct LDR + HDR and a bound generated material: {path}"
                        )));
                    }
                    self.runtime_materials.insert(path.into());
                } else {
                    self.cubemap_pair(&parameter.value)?;
                }
            }
            if matches!(
                key.as_str(),
                "$basetexture" | "$bumpmap" | "$detail" | "%tooltexture"
            ) {
                self.edge()?;
                let target = logical_path(&parameter.value.to_ascii_lowercase(), false)?;
                let layout = self.texture(&target, TextureRole::image(key))?;
                if key == "$detail" && layout.flags & source_formats::vtf::FLAG_SSBUMP != 0 {
                    return Err(invalid(format!(
                        "SSBump detail overrides the generic liquid blend mode: {target}"
                    )));
                }
                if layout.first_frame != 0 {
                    return Err(invalid(format!(
                        "Generic liquid textures require first_frame 0: {target}"
                    )));
                }
            }
        }
        self.completed.insert(path.into());
        Ok(())
    }

    fn cubemap_pair(&mut self, reference: &str) -> io::Result<()> {
        canonical_path(reference)?;
        let target = source_formats::vmt::cubemap_path(reference, false)?;
        let hdr_path = source_formats::vmt::cubemap_path(reference, true)?;
        let ldr = self.texture(&target, TextureRole::Cubemap { hdr: false })?;
        let hdr = self.texture(&hdr_path, TextureRole::Cubemap { hdr: true })?;
        if (ldr.width, ldr.height, ldr.mips) != (hdr.width, hdr.height, hdr.mips) {
            return Err(invalid(format!(
                "Water LDR/HDR cubemap layouts differ: {target} and {hdr_path}"
            )));
        }
        Ok(())
    }

    fn texture(&mut self, path: &str, role: TextureRole) -> io::Result<TextureLayout> {
        let layout = if let Some(layout) = self.textures.get(path) {
            *layout
        } else {
            let bytes = self.read(path, false)?;
            let texture = Vtf::parse(bytes)
                .map_err(|error| invalid(format!("Unsupported Water VTF {path}: {error}")))?;
            if texture.version.1 > 4 {
                return Err(invalid(format!(
                    "Water VTF version is unsupported by CS:S; requires 7.0 through 7.4: {path}"
                )));
            }
            if texture.width > MAX_TEXTURE_AXIS
                || texture.height > MAX_TEXTURE_AXIS
                || texture.depth != 1
                || texture.authored_depth.is_some_and(|depth| depth != 1)
                || texture.authored_frames != 1
            {
                return Err(invalid(format!(
                    "Water texture is outside the static one-frame depth-one subset: {path}"
                )));
            }
            if texture
                .reflectivity
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
            {
                return Err(invalid(format!(
                    "Water texture reflectivity must be finite and nonnegative: {path}"
                )));
            }
            if texture.format == ImageFormat::Rgba16161616F {
                for mip in 0..texture.mip_count {
                    for face in 0..texture.faces {
                        let image = texture.image_data(mip, 0, face).map_err(|error| {
                            invalid(format!("Water HDR image is unavailable: {path}: {error}"))
                        })?;
                        for chunk in image.chunks(HDR_CHECK_BYTES) {
                            self.checkpoint()?;
                            for channel in chunk.as_chunks::<2>().0 {
                                let bits = u16::from_le_bytes(*channel);
                                if bits & 0x7c00 == 0x7c00
                                    || bits & 0x8000 != 0 && bits & 0x7fff != 0
                                {
                                    return Err(invalid(format!(
                                        "Water HDR channels must be finite and nonnegative: {path}"
                                    )));
                                }
                            }
                        }
                    }
                }
            }
            let layout = TextureLayout {
                version: texture.version,
                width: texture.width,
                height: texture.height,
                mips: texture.mip_count,
                flags: texture.flags,
                cube: texture.flags & ENVMAP_FLAG != 0,
                faces: texture.faces,
                first_frame: texture.first_frame,
                format: texture.format,
            };
            self.textures.insert(path.into(), layout);
            layout
        };
        if role != TextureRole::EditorImage {
            source_formats::vtf::validate_native_mips(
                [layout.width, layout.height, 1],
                layout.flags,
                layout.mips,
            )
            .map_err(|error| invalid(format!("Unsupported Water VTF {path}: {error}")))?;
        }
        if let TextureRole::Cubemap { hdr } = role {
            // CS:S reads seven stored faces for every VTF 7.4 cubemap.
            let generated = self.generated.cubemaps.contains(path);
            if !(layout.version == (7, 4) || generated && layout.version == (7, 2))
                || !layout.cube
                || layout.width != layout.height
                || layout.faces != 7
                || layout.first_frame != 0
            {
                return Err(invalid(format!(
                    "Water cubemap requires VTF 7.4, seven stored square faces and first_frame 0: {path}"
                )));
            }
            let supported = if hdr {
                layout.format == ImageFormat::Rgba16161616F
            } else {
                matches!(
                    layout.format,
                    ImageFormat::Rgba8888
                        | ImageFormat::Bgra8888
                        | ImageFormat::Bgrx8888
                        | ImageFormat::Rgb888
                        | ImageFormat::Bgr888
                        | ImageFormat::Dxt1
                        | ImageFormat::Dxt3
                        | ImageFormat::Dxt5
                ) || generated
                    && matches!(
                        layout.format,
                        ImageFormat::Abgr8888
                            | ImageFormat::Argb8888
                            | ImageFormat::Dxt1OneBitAlpha
                    )
            };
            if !supported {
                return Err(invalid(format!(
                    "Water cubemap uses an unsupported {} color format: {path}",
                    if hdr { "HDR" } else { "LDR" }
                )));
            }
        } else if layout.cube || layout.faces != 1 {
            return Err(invalid(format!(
                "Water 2D texture has a cubemap layout: {path}"
            )));
        }
        Ok(layout)
    }
}
