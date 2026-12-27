use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::f64::consts::PI;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::Arc;

use glam::{DVec2, DVec3};
use source_formats::bsp::{self, Bsp, Edge, LightingKind, TexInfo, surf};
use source_formats::gamefs::{GameFs, asset_relative};
use source_formats::vmf::{Entity, Properties, Solid};

use super::bake::{Allocation, Budget};
use super::radiance::SourceBoundary;
use super::shadows::{ShadowIndex, ShadowObject};
use super::terrain_shadows::TerrainTriangle;
use super::transport::Scene;
use super::{Occluder, ReceiverAngularMode};
use crate::asset_sources::BuildMaterialSources;
use crate::materials::{Materials, Requirements};
use crate::{Control, Diagnostic, Options, Report, SkyQuality, map::Map};

mod cutout;
mod exact;
pub(super) mod native;
mod texture;

pub const MATERIAL_EMISSION_FILE_KEY: &str = "_hammerr_emission_file";
pub const MATERIAL_EMISSION_NATIVE_DIRECT_KEY: &str = "_hammerr_emission_native_direct";
pub const MATERIAL_EMISSION_EXACT_VISIBILITY_KEY: &str = "_hammerr_emission_exact_visibility";
pub const MAX_MATERIAL_EMISSION_FILE_PATH_BYTES: usize = 1024;
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_RECORDS: usize = 4096;
const MAX_LINE_BYTES: usize = 1024;
const MAX_SOURCE_SIDES: usize = 65_536;
const MAX_TRIANGLES: usize = 262_144;
const MAX_CELLS: usize = 262_144;
const MAX_DEPTH: usize = 48;
const MAX_EXACT_RECEIVER_ERROR: f64 = 1.0e-9;
const RATIONAL_ACCUMULATION_WORK: usize = 64;
const RATIONAL_RECEIVER_ACCOUNTING_WORK: usize = 32;
const BOUNDARY_REFINEMENT: f64 = 16.0;
const LIGHTMAP_SCALE: f64 = 255.0;
const ARITHMETIC_OPERATIONS: f64 = 256.0;
const SAMPLE_WEIGHTS: [[f64; 3]; 4] = [
    [1.0 / 3.0; 3],
    [2.0 / 3.0, 1.0 / 6.0, 1.0 / 6.0],
    [1.0 / 6.0, 2.0 / 3.0, 1.0 / 6.0],
    [1.0 / 6.0, 1.0 / 6.0, 2.0 / 3.0],
];

#[derive(Debug, Clone, serde::Serialize)]
pub struct MaterialEmissionStats {
    pub file: String,
    pub source_sha256: String,
    pub declared_materials: usize,
    pub matched_sides: usize,
    pub source_faces: usize,
    pub source_triangles: usize,
    pub textured_materials: usize,
    pub decoded_texture_texels: usize,
    pub texture_rectangles: usize,
    pub textured_source_faces: usize,
    pub integration_triangles: usize,
    pub source_area: f64,
    pub channel_flux: [[f64; 3]; 2],
    pub maximum_cell_angle_degrees: f64,
    pub boundary_cell_angle_degrees: f64,
    pub channel_cells: [usize; 2],
    pub channel_rays: [usize; 2],
    pub native_surface_lights: [usize; 2],
    pub native_policy: &'static str,
    pub visibility_policy: &'static str,
    pub maximum_visibility_conversion_error: f64,
    pub total_visibility_conversion_error: f64,
    pub visibility_conversion_error_scope: &'static str,
    pub channel_native_integration_cells: [usize; 2],
    pub channel_rational_integration_cells: [usize; 2],
    pub channel_rational_numeric_work: [usize; 2],
    pub channel_maximum_rational_integral_error: [f64; 2],
    pub channel_total_rational_integral_error: [f64; 2],
    pub channel_maximum_visibility_integral_error: [f64; 2],
    pub channel_total_visibility_integral_error: [f64; 2],
    pub visibility_integral_error_scope: &'static str,
    pub rational_integration_policy: &'static str,
    pub numeric_work_policy: &'static str,
}

pub fn validate_material_emission_file(value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(());
    }
    if value.len() > MAX_MATERIAL_EMISSION_FILE_PATH_BYTES
        || !value.is_ascii()
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b'\\')
        || value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || asset_relative(value).is_err()
    {
        return Err("Emission file requires an ASCII mounted relative asset path of at most 1024 bytes, without traversal, empty components or backslashes".into());
    }
    Ok(())
}

pub fn is_material_emission_key(key: &str) -> bool {
    key.trim_end_matches(' ')
        .split('#')
        .next()
        .unwrap_or(key)
        .eq_ignore_ascii_case(MATERIAL_EMISSION_FILE_KEY)
}

pub fn material_emission_file_field(properties: &Properties) -> Result<Option<&str>, String> {
    let mut fields = properties
        .iter()
        .filter(|(key, _)| is_material_emission_key(key));
    let Some((key, value)) = fields.next() else {
        return Ok(None);
    };
    if key != MATERIAL_EMISSION_FILE_KEY || fields.next().is_some() {
        return Err(
            "Material emission requires one canonical _hammerr_emission_file world field".into(),
        );
    }
    Ok(Some(value))
}

fn is_emission_policy_key(key: &str, canonical: &str) -> bool {
    key.trim_end_matches(' ')
        .split('#')
        .next()
        .unwrap_or(key)
        .eq_ignore_ascii_case(canonical)
}

fn emission_policy_field<'a>(
    properties: &'a Properties,
    canonical: &str,
    label: &str,
) -> Result<Option<&'a str>, String> {
    let mut fields = properties
        .iter()
        .filter(|(key, _)| is_emission_policy_key(key, canonical));
    let Some((key, value)) = fields.next() else {
        return Ok(None);
    };
    if key != canonical || fields.next().is_some() {
        return Err(format!(
            "{label} requires one canonical {canonical} world field"
        ));
    }
    Ok(Some(value))
}

fn validate_emission_policy(value: &str, label: &str) -> Result<(), String> {
    if !matches!(value, "0" | "1") {
        return Err(format!("{label} requires exactly 0 or 1"));
    }
    Ok(())
}

fn emission_policy(properties: &Properties, canonical: &str, label: &str) -> Result<bool, String> {
    let Some(value) = emission_policy_field(properties, canonical, label)? else {
        return Ok(false);
    };
    validate_emission_policy(value, label)?;
    let enabled = value == "1";
    if enabled {
        let path = material_emission_file_field(properties)?
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{label} requires a nonblank Emission file"))?;
        validate_material_emission_file(path)?;
    }
    Ok(enabled)
}

pub fn is_material_emission_native_direct_key(key: &str) -> bool {
    is_emission_policy_key(key, MATERIAL_EMISSION_NATIVE_DIRECT_KEY)
}

pub fn validate_material_emission_native_direct(value: &str) -> Result<(), String> {
    validate_emission_policy(value, "Native direct emission")
}

pub fn material_emission_native_direct_field(
    properties: &Properties,
) -> Result<Option<&str>, String> {
    emission_policy_field(
        properties,
        MATERIAL_EMISSION_NATIVE_DIRECT_KEY,
        "Native direct emission",
    )
}

pub fn material_emission_native_direct(properties: &Properties) -> Result<bool, String> {
    emission_policy(
        properties,
        MATERIAL_EMISSION_NATIVE_DIRECT_KEY,
        "Native direct emission",
    )
}

pub fn is_material_emission_exact_visibility_key(key: &str) -> bool {
    is_emission_policy_key(key, MATERIAL_EMISSION_EXACT_VISIBILITY_KEY)
}

pub fn validate_material_emission_exact_visibility(value: &str) -> Result<(), String> {
    validate_emission_policy(value, "Exact emission visibility")
}

pub fn material_emission_exact_visibility_field(
    properties: &Properties,
) -> Result<Option<&str>, String> {
    emission_policy_field(
        properties,
        MATERIAL_EMISSION_EXACT_VISIBILITY_KEY,
        "Exact emission visibility",
    )
}

pub fn material_emission_exact_visibility(properties: &Properties) -> Result<bool, String> {
    emission_policy(
        properties,
        MATERIAL_EMISSION_EXACT_VISIBILITY_KEY,
        "Exact emission visibility",
    )
}

pub(crate) fn file(properties: &Properties) -> Result<Option<&str>, String> {
    material_emission_native_direct(properties)?;
    material_emission_exact_visibility(properties)?;
    let Some(value) = material_emission_file_field(properties)? else {
        return Ok(None);
    };
    validate_material_emission_file(value)?;
    Ok((!value.trim().is_empty()).then_some(value.trim()))
}

#[derive(Clone, Copy, Default)]
struct Declaration {
    id: usize,
    channels: [Option<DVec3>; 2],
    textured: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceOwner {
    World,
    Model(u32),
}

#[derive(Clone, Copy)]
struct AdmittedSide {
    declaration: usize,
    owner: SourceOwner,
}

pub(crate) struct Input<'a> {
    pub(super) budget: Budget<'a>,
    declarations: Declarations,
}

#[derive(Default)]
struct RadFile {
    materials: BTreeMap<String, Declaration>,
    forced_texture_shadows: BTreeSet<String>,
}

fn texture_shadow_model(name: &str) -> Result<String, String> {
    let name = name.to_ascii_lowercase();
    let name = name.strip_prefix("models/").unwrap_or(&name);
    let name = name.strip_suffix(".mdl").unwrap_or(name);
    if name.contains(['.', '\\', '"']) || name.split('/').any(str::is_empty) {
        return Err(
            "forcetextureshadow requires a relative model path with optional models/ and .mdl"
                .into(),
        );
    }
    let path = source_formats::mdl::model_path(&format!("models/{name}.mdl"))?;
    bsp::StaticProps::model_record(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

fn material_name(value: &str) -> Result<String, String> {
    if value.is_empty() || !value.is_ascii() || value.len() > MAX_LINE_BYTES {
        return Err("Material emission needs a bounded ASCII material name".into());
    }
    let path = source_formats::vmt::material_path(value);
    let value = path
        .strip_prefix("materials/")
        .and_then(|value| value.strip_suffix(".vmt"))
        .ok_or("Emission material path is invalid")?;
    if value.is_empty() {
        return Err("Emission material name is empty".into());
    }
    validate_material_emission_file(value)?;
    Ok(value.to_owned())
}

fn decimal(value: &str) -> Result<f64, String> {
    if value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b".+-eE".contains(&byte))
    {
        return Err("Material emission numbers require bounded decimal syntax".into());
    }
    let value = value
        .parse::<f64>()
        .map_err(|_| "Invalid material emission decimal")?;
    if !value.is_finite() || value < 0.0 {
        return Err("Material emission values must be finite and nonnegative".into());
    }
    Ok(value)
}

fn rgb_to_linear(value: DVec3) -> DVec3 {
    value.map(|value| (value / LIGHTMAP_SCALE).powf(2.2))
}

fn parse(text: &str, budget: &mut Budget<'_>) -> Result<RadFile, String> {
    if !text.is_ascii() {
        return Err("Material emission file must be ASCII".into());
    }
    let mut file = RadFile::default();
    let mut records = 0;
    for (line, value) in text.lines().enumerate() {
        budget.consume(1 + value.len().div_ceil(64))?;
        if value.len() > MAX_LINE_BYTES {
            return Err(format!(
                "Emission file line {} exceeds 1024 bytes",
                line + 1
            ));
        }
        let value = value.trim();
        if value.is_empty() || value.starts_with("//") {
            continue;
        }
        records += 1;
        if records > MAX_RECORDS {
            return Err("Material emission exceeds 4096 records".into());
        }
        let checked = (|| {
            let mut values = value.split_ascii_whitespace();
            let first = values.next().ok_or("Missing emission material")?;
            let (channels, name) = match first {
                "ldr:" => (
                    [true, false],
                    values.next().ok_or("Missing LDR emission material")?,
                ),
                "hdr:" => (
                    [false, true],
                    values.next().ok_or("Missing HDR emission material")?,
                ),
                _ => ([true; 2], first),
            };
            if name == "forcetextureshadow" {
                if channels != [true; 2] {
                    return Err("forcetextureshadow applies to both lighting channels".into());
                }
                let (Some(model), None) = (values.next(), values.next()) else {
                    return Err("forcetextureshadow requires one model path".into());
                };
                let path = texture_shadow_model(model)?;
                if !file.forced_texture_shadows.insert(path) {
                    return Err(format!("Duplicate forcetextureshadow for {model}"));
                }
                return Ok(());
            }
            let (textured, name) = if name == "texture:" {
                (
                    true,
                    values.next().ok_or("Missing texture emission material")?,
                )
            } else {
                (false, name)
            };
            let name = material_name(name)?;
            let mut numbers = [0.0; 4];
            for number in &mut numbers {
                *number = decimal(values.next().ok_or("Emission requires R G B brightness")?)?;
            }
            if values.next().is_some() || numbers[..3].iter().any(|value| *value > LIGHTMAP_SCALE) {
                return Err(
                    "Emission requires exactly R G B brightness, with RGB between 0 and 255".into(),
                );
            }
            let radiance = rgb_to_linear(DVec3::new(numbers[0], numbers[1], numbers[2]))
                * (numbers[3] / LIGHTMAP_SCALE);
            if !radiance.is_finite() {
                return Err("Material emission radiance overflow".into());
            }
            let declaration = file.materials.entry(name.clone()).or_default();
            if declaration.channels.iter().any(Option::is_some) && declaration.textured != textured
            {
                return Err(format!(
                    "Material {name} mixes uniform and texture emission modes"
                ));
            }
            declaration.textured = textured;
            for (index, enabled) in channels.into_iter().enumerate() {
                if enabled && declaration.channels[index].replace(radiance).is_some() {
                    return Err(format!(
                        "Duplicate emission assignment for {name}, channel {index}"
                    ));
                }
            }
            Ok::<(), String>(())
        })();
        checked.map_err(|error| format!("Emission file line {}: {error}", line + 1))?;
    }
    for (id, declaration) in file.materials.values_mut().enumerate() {
        declaration.id = id;
    }
    Ok(file)
}

fn maximum_angle(quality: SkyQuality) -> f64 {
    match quality {
        SkyQuality::Fast => 8.0,
        SkyQuality::Balanced => 4.0,
        SkyQuality::Detailed => 1.0,
    }
}

pub(crate) fn preflight<'a>(
    instances: &crate::instances::Prepared<'_>,
    caster_requests: &[&Entity],
    fs: &GameFs,
    sources: &BuildMaterialSources,
    options: Options,
    control: &'a Control,
    report: &mut Report,
) -> Result<Option<Input<'a>>, String> {
    let vmf = instances.compilation_vmf()?;
    let Some(path) = file(&vmf.world.properties)? else {
        return Ok(None);
    };
    let native_enabled = material_emission_native_direct(&vmf.world.properties)?;
    let exact_enabled = material_emission_exact_visibility(&vmf.world.properties)?;
    let mut budget = Budget::with_options(control, options);
    let allocation =
        budget.reserve_bytes(MAX_FILE_BYTES * 128 + MAX_RECORDS * 1024 + MAX_SOURCE_SIDES * 128)?;
    budget.consume(1)?;
    let asset = sources
        .read_asset(fs, path, MAX_FILE_BYTES)
        .map_err(|error| format!("Emission file {path}: {error}"))?
        .ok_or_else(|| format!("Emission file {path} was not found in mounted assets"))?;
    budget.consume(asset.bytes().len().div_ceil(64))?;
    let text = std::str::from_utf8(asset.bytes()).map_err(|_| "Emission file must be ASCII")?;
    let file = parse(text, &mut budget)?;
    let _material_preparation =
        budget.reserve_bytes(crate::materials::MAX_GEOMETRY_MATERIAL_ALLOCATION_BYTES)?;
    let mut materials = Materials::with_build_sources(fs, Requirements::GeometrySemantics, sources);
    let mut assets = super::props::Assets::for_brushes(fs, sources);
    let _caster_allocation = budget.reserve_bytes(
        caster_requests
            .len()
            .checked_mul(128)
            .ok_or("Emission caster lookup allocation overflow")?,
    )?;
    let mut casters = BTreeSet::new();
    for entity in caster_requests {
        budget.consume(1)?;
        casters.insert(entity.id);
    }
    let mut checked = BTreeSet::new();
    let mut sides = BTreeMap::new();
    let mut textures = BTreeMap::new();
    for (solid, owner) in vmf
        .world
        .solids
        .iter()
        .map(|solid| (solid, Some(SourceOwner::World)))
        .chain(
            vmf.entities
                .iter()
                .filter(|entity| !entity.hidden)
                .flat_map(|entity| {
                    let owner = if map_core::brush::is_detail(entity) {
                        Some(SourceOwner::World)
                    } else if casters.contains(&entity.id) {
                        Some(SourceOwner::Model(entity.id))
                    } else {
                        None
                    };
                    entity.solids.iter().map(move |solid| (solid, owner))
                }),
        )
    {
        if solid.hidden {
            continue;
        }
        admit_solid(
            solid,
            owner,
            options,
            &file.materials,
            &mut materials,
            &mut assets,
            &mut checked,
            &mut sides,
            &mut textures,
            &mut budget,
            instances,
            fs,
            sources,
        )?;
    }
    let angle = maximum_angle(options.sky_quality);
    let stats = MaterialEmissionStats {
        file: path.into(),
        source_sha256: crate::asset_sources::hash(asset.bytes()),
        declared_materials: file.materials.len(),
        matched_sides: sides.len(),
        source_faces: 0,
        source_triangles: 0,
        textured_materials: textures.len(),
        decoded_texture_texels: textures.values().map(texture::Texture::texels).sum(),
        texture_rectangles: textures.values().map(texture::Texture::rectangles).sum(),
        textured_source_faces: 0,
        integration_triangles: 0,
        source_area: 0.0,
        channel_flux: [[0.0; 3]; 2],
        maximum_cell_angle_degrees: angle,
        boundary_cell_angle_degrees: angle / BOUNDARY_REFINEMENT,
        channel_cells: [0; 2],
        channel_rays: [0; 2],
        native_surface_lights: [0; 2],
        visibility_policy: if exact_enabled {
            "exact_byte_coverage_original_plane_native_axial_or_rational_boundary_kernel"
        } else {
            "sampled_segments"
        },
        maximum_visibility_conversion_error: 0.0,
        total_visibility_conversion_error: 0.0,
        visibility_conversion_error_scope: "native_axial_fragment_conversion_only_dimensionless_before_radiance",
        channel_native_integration_cells: [0; 2],
        channel_rational_integration_cells: [0; 2],
        channel_rational_numeric_work: [0; 2],
        channel_maximum_rational_integral_error: [0.0; 2],
        channel_total_rational_integral_error: [0.0; 2],
        channel_maximum_visibility_integral_error: [0.0; 2],
        channel_total_visibility_integral_error: [0.0; 2],
        visibility_integral_error_scope: "per_LDR_HDR_receiver_dimensionless_sum_of_native_fragment_conversion_and_rational_integration_enclosures_before_radiance_excludes_legacy_native_angular_arithmetic_native_prefix_accumulation_and_final_lighting_scaling",
        rational_integration_policy: "oblique_or_prop_texel_rational_domain_boundary_integral_exact_ray_cross_dot_certified_positive_sqrt_atan2_via_half_angle_reduced_interval_atan_alternating_Horner_through_degree33_with_tail_exact_rational_Machin_pi_bracket_completed_domain_triangle_cells_no_subdivision",
        numeric_work_policy: "per_LDR_HDR_rational_boundary_kernel_and_RGB_accumulation_raw_work_units_charged_once_to_shared_budget_native_path_zero_exact_geometry_retains_existing_8x_charge",
        native_policy: if native_enabled {
            "native_centroid_direct_indexed_reflected_ambient"
        } else {
            "indexed_ambient_only_no_emission_worldlights"
        },
    };
    let visibility = if exact_enabled {
        "Exact emission visibility integrates original byte-coverage domains with additive saturated transport: prop lightmap texels and oblique sources use a rational-domain analytic boundary integral. Other axial sources use the certified native analytic kernel. The boundary integral works with exact ray cross/dot products and certified positive sqrt, atan2 and pi enclosures. Rational cells count completed domain triangles without subdivision. Source geometry, shadow points and native centroid policy remain unchanged; unsupported providers, sources, arithmetic or exhausted resources fail the request"
    } else {
        "Material emission uses sampled segment shadows"
    };
    report.diagnostics.push(Diagnostic::info(format!(
        "Material emission: {} declarations match {} original world/detail or stationary Shadows Yes brush-model sides, {} textured materials; {}. {visibility}. {}",
        file.materials.len(), sides.len(), textures.len(), if options.lighting.performs_lighting() { "baking requested" } else { "not baked in Fullbright" },
        if native_enabled {
            "Native direct emission is an explicit centroid point approximation with limited native slots and ambient folding; the engine's affected-dynamic-light VHV fallback can add baked static direct again. Indexed ambient omits intrinsic emission and retains reflected emission; baked direct remains enabled. No exact finite-source native response or shader glow"
        } else {
            "Radiance uses actual finite source area, nearest mip0 base-texture RGB where requested and indexed model ambient only; no native emission world lights or shader glow"
        }
    ), None, None));
    budget.consume(0)?;
    Ok(Some(Input {
        budget,
        declarations: Declarations {
            file,
            sides,
            textures,
            sources: sources.clone(),
            stats,
            native_enabled,
            exact_enabled,
            _allocation: allocation,
        },
    }))
}

#[allow(clippy::too_many_arguments)]
fn admit_solid(
    solid: &Solid,
    owner: Option<SourceOwner>,
    options: Options,
    declarations: &BTreeMap<String, Declaration>,
    materials: &mut Materials<'_>,
    assets: &mut super::props::Assets<'_, '_>,
    checked: &mut BTreeSet<usize>,
    sides: &mut BTreeMap<u32, AdmittedSide>,
    textures: &mut BTreeMap<usize, texture::Texture>,
    budget: &mut Budget<'_>,
    instances: &crate::instances::Prepared<'_>,
    fs: &GameFs,
    sources: &BuildMaterialSources,
) -> Result<(), String> {
    let terrain = solid.sides.iter().any(|side| side.displacement.is_some());
    for side in &solid.sides {
        budget.consume(1 + side.material.len().div_ceil(64))?;
        if side.material.len() > MAX_LINE_BYTES || !side.material.is_ascii() {
            continue;
        }
        let Ok(name) = material_name(&side.material) else {
            continue;
        };
        let Some(declaration) = declarations.get(&name) else {
            continue;
        };
        let result = (|| {
            let Some(owner) = owner.filter(|_| !terrain) else {
                return Err("Emission sources require ordinary flat world/detail brushes or admitted stationary func_brush models with Shadows Yes; terrain, unrequested and moving model sources are unavailable".into());
            };
            if options.lighting.performs_lighting()
                && (declaration.channels[0].is_none()
                    || (options.lighting == crate::LightingMode::DirectLdrHdr
                        && declaration.channels[1].is_none()))
            {
                return Err(
                    "Emission source is missing a declaration for a requested lighting channel"
                        .into(),
                );
            }
            let index = if let Some(index) = materials.cached(&name) {
                index
            } else {
                budget.consume(crate::materials::MAX_GEOMETRY_MATERIAL_BYTES.div_ceil(64))?;
                materials.load(&name)?
            };
            let info = materials.get(index);
            if !crate::instances::brush_models::ordinary(info)
                || !info.draws
                || info.surface & (surf::NODRAW | surf::SKY | surf::SKY2D) != 0
            {
                return Err(format!(
                    "Material {name} is not an ordinary drawn opaque emission source"
                ));
            }
            if checked.insert(index) {
                let _parsed = budget.reserve_bytes(
                    crate::MAX_BRUSH_SHADOW_MATERIAL_BYTES
                        * 128
                        * (source_formats::vmt::MAX_PATCH_DEPTH + 1),
                )?;
                let material = assets.brush_opaque_material(&name, budget)?;
                if declaration.textured {
                    let texture = texture::load(&material, fs, sources, budget)?;
                    textures.insert(declaration.id, texture);
                }
            }
            if sides.len() == MAX_SOURCE_SIDES {
                return Err("Emission exceeds 65536 matched original sides".into());
            }
            if sides
                .insert(
                    side.id,
                    AdmittedSide {
                        declaration: declaration.id,
                        owner,
                    },
                )
                .is_some()
            {
                return Err("Emission original side identity is ambiguous".into());
            }
            Ok::<(), String>(())
        })();
        result.map_err(|error| {
            format!(
                "Material emission {}: {error}",
                source_location(instances, solid.id, side.id)
            )
        })?;
    }
    Ok(())
}

fn source_location(instances: &crate::instances::Prepared<'_>, solid: u32, side: u32) -> String {
    if let Some((owner, path, original_solid, original_side)) = instances.face_origin(side) {
        format!(
            "entity:{owner} instance {} child solid:{original_solid} side:{original_side} (assembled solid:{solid} side:{side})",
            map_core::entity_helpers::bounded_preview(path, 512)
        )
    } else {
        format!("solid:{solid} side:{side}")
    }
}

impl<'a> Input<'a> {
    pub(crate) fn stats(&self) -> MaterialEmissionStats {
        self.declarations.stats.clone()
    }

    pub(super) fn into_parts(self) -> (Budget<'a>, Declarations) {
        (self.budget, self.declarations)
    }
}

pub(super) struct Declarations {
    file: RadFile,
    sides: BTreeMap<u32, AdmittedSide>,
    textures: BTreeMap<usize, texture::Texture>,
    sources: BuildMaterialSources,
    stats: MaterialEmissionStats,
    native_enabled: bool,
    exact_enabled: bool,
    _allocation: Allocation,
}

impl Declarations {
    pub(super) fn forces_texture_shadow(&self, model_path: &str) -> bool {
        self.file.forced_texture_shadows.contains(model_path)
    }

    pub(super) fn exact_visibility(&self) -> bool {
        self.exact_enabled
    }
}

type SourceFragments = BTreeMap<[u8; 3], Vec<[DVec3; 3]>>;

struct Source {
    face: usize,
    material: Option<Arc<str>>,
    texinfo: usize,
    world_plane: Option<usize>,
    location: String,
    triangles: Vec<[DVec3; 3]>,
    radiance: [DVec3; 2],
    boundary: SourceBoundary,
    exact_face: Option<Rc<exact::SourceFace>>,
}

pub(super) struct NativePatch<'a> {
    pub face: usize,
    pub material: &'a Arc<str>,
    pub points: &'a [DVec3; 3],
    pub radiance: DVec3,
    pub equation: map_core::Plane,
    pub style: u8,
    pub texinfo: usize,
    pub world_plane: Option<usize>,
}

pub(super) struct Prepared {
    sources: Vec<Source>,
    cutouts: Option<cutout::Cache>,
    stats: MaterialEmissionStats,
    cells: [Cell<usize>; 2],
    rays: [Cell<usize>; 2],
    native_enabled: bool,
    exact_enabled: bool,
    native_surface_lights: [Cell<usize>; 2],
    maximum_conversion_error: Cell<f64>,
    total_conversion_error: Cell<f64>,
    native_integration_cells: [Cell<usize>; 2],
    rational_integration_cells: [Cell<usize>; 2],
    rational_numeric_work: [Cell<usize>; 2],
    maximum_rational_error: [Cell<f64>; 2],
    total_rational_error: [Cell<f64>; 2],
    maximum_integral_error: [Cell<f64>; 2],
    total_integral_error: [Cell<f64>; 2],
    _allocation: Allocation,
}

#[derive(Clone, Copy)]
struct Patch {
    points: [DVec3; 3],
    depth: usize,
}

fn add_cell_count(counter: &Cell<usize>, amount: usize) -> Result<(), String> {
    counter.set(
        counter
            .get()
            .checked_add(amount)
            .ok_or("Emission integration counter overflow")?,
    );
    Ok(())
}

fn add_error_bound(accumulated: f64, error: f64) -> Result<f64, String> {
    if !error.is_finite() || error < 0.0 {
        return Err("Emission integration error bound must be finite and nonnegative".into());
    }
    let sum = if error > 0.0 {
        (accumulated + error).next_up()
    } else {
        accumulated
    };
    if !sum.is_finite() {
        return Err("Emission integration error accounting overflow".into());
    }
    Ok(sum)
}

fn add_rational_integral(
    integral: &mut DVec3,
    value: DVec3,
    numeric_work: &Cell<usize>,
    budget: &mut Budget<'_>,
) -> Result<f64, String> {
    budget.consume(RATIONAL_ACCUMULATION_WORK)?;
    add_cell_count(numeric_work, RATIONAL_ACCUMULATION_WORK)?;
    let sum = *integral + value;
    if !value.is_finite() || value.min_element() < 0.0 || !sum.is_finite() {
        return Err("Emission rational integral must be finite and nonnegative".into());
    }
    let error = (0..3)
        .map(|axis| {
            if integral[axis] == 0.0 || value[axis] == 0.0 {
                0.0
            } else {
                sum[axis].next_up() - sum[axis]
            }
        })
        .fold(0.0_f64, f64::max);
    if !error.is_finite() {
        return Err("Emission rational summation error bound overflow".into());
    }
    *integral = sum;
    Ok(error)
}

pub(super) struct Context<'a> {
    pub shadows: &'a ShadowIndex<Occluder>,
    pub terrain: &'a ShadowIndex<TerrainTriangle>,
    pub props: &'a ShadowIndex<super::props::PropTriangle>,
    pub model: Option<&'a ShadowIndex<Occluder>>,
    pub skip_owner: Option<u32>,
}

pub(super) struct Sample {
    pub point: DVec3,
    pub normal: DVec3,
    pub origin: DVec3,
    pub face: Option<usize>,
    pub receiving_triangle: Option<super::props::PropPrimitive>,
    pub angular: ReceiverAngularMode,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    declarations: &Declarations,
    map: &Map<'_>,
    bsp: &Bsp,
    scopes: &[super::models::Scope],
    face_sources: &[Arc<[u32]>],
    instances: &crate::instances::Prepared<'_>,
    fs: &GameFs,
    shadows: &ShadowIndex<Occluder>,
    model_shadows: &[Option<ShadowIndex<Occluder>>],
    terrain_shadows: &ShadowIndex<TerrainTriangle>,
    prop_shadows: &ShadowIndex<super::props::PropTriangle>,
    budget: &mut Budget<'_>,
) -> Result<Prepared, String> {
    budget.consume(0)?;
    if !map.materials.uses_build_sources(&declarations.sources) {
        return Err("Material emission requires the map's original material capture".into());
    }
    if map.entities[0]
        .origin
        .is_some_and(|origin| origin != DVec3::ZERO)
    {
        return Err("Material emission requires a zero-origin world coordinate frame".into());
    }
    let decoded_bytes = [
        bsp::lump::FACES,
        bsp::lump::TEXINFO,
        bsp::lump::VERTEXES,
        bsp::lump::EDGES,
        bsp::lump::SURFEDGES,
    ]
    .into_iter()
    .try_fold(0usize, |bytes, index| {
        bytes.checked_add(bsp.lumps[index].data.len())
    })
    .ok_or("Emission decoded geometry allocation overflow")?;
    let _decoded = budget.reserve_bytes(decoded_bytes)?;
    budget.consume(decoded_bytes.div_ceil(64))?;
    let faces = bsp
        .lighting_faces(LightingKind::Ldr)
        .map_err(|error| error.to_string())?;
    let infos = bsp
        .records::<TexInfo>()
        .map_err(|error| error.to_string())?;
    let vertices = bsp.vertices().map_err(|error| error.to_string())?;
    let edges = bsp.records::<Edge>().map_err(|error| error.to_string())?;
    let surfedges = bsp.surfedges().map_err(|error| error.to_string())?;
    if face_sources.len() != faces.len() {
        return Err("Emission face contributors disagree with emitted geometry".into());
    }
    let cutouts = if declarations.exact_enabled {
        Some(admit_exact_providers(
            declarations,
            map,
            scopes,
            fs,
            shadows,
            model_shadows,
            terrain_shadows,
            prop_shadows,
            instances,
            budget,
        )?)
    } else {
        None
    };
    let source_side_count = declarations.sides.len();
    let mut allocation = budget.reserve_bytes(
        source_side_count
            .checked_mul(128)
            .ok_or("Emission source-side allocation overflow")?
            + faces.len() * (size_of::<Source>() * 2 + 1024)
            + MAX_TRIANGLES * size_of::<[DVec3; 3]>()
            + (MAX_DEPTH + 2) * size_of::<Patch>()
            + map.brushes.len() * 128,
    )?;
    let mut owners = BTreeMap::new();
    for scope in scopes {
        budget.consume(1)?;
        let entity = &map.entities[scope.entity];
        let source_owner = if scope.entity == 0 {
            SourceOwner::World
        } else {
            SourceOwner::Model(entity.id)
        };
        for &owner in &entity.brushes {
            budget.consume(1)?;
            for side in &map.brushes[owner].sides {
                budget.consume(1)?;
                let Some(id) = side.source_id.filter(|_| !side.bevel) else {
                    continue;
                };
                let Some(admitted) = declarations.sides.get(&id) else {
                    continue;
                };
                if admitted.owner != source_owner || !scope.reflected_source {
                    return Err(
                        "Emission source lost its admitted world or stationary global-caster scope"
                            .into(),
                    );
                }
                if owners.insert(id, (owner, side, scope.entity)).is_some() {
                    return Err("Emission original side ownership is ambiguous".into());
                }
            }
        }
    }
    let mut sources = Vec::new();
    let mut stats = declarations.stats.clone();
    let mut texture_work = texture::Counters::default();
    for (scope, index) in scopes
        .iter()
        .flat_map(|scope| scope.faces.clone().map(move |index| (scope, index)))
    {
        budget.consume(1)?;
        let face = &faces[index];
        let info = &infos[face.texinfo as usize];
        let material = map.materials.get(map.texdata[info.texdata as usize]);
        let name = material_name(&material.name).unwrap_or_else(|_| material.name.clone());
        budget.consume(face_sources[index].len())?;
        if !face_sources[index]
            .iter()
            .any(|id| declarations.sides.contains_key(id))
            && !declarations.file.materials.contains_key(&name)
        {
            continue;
        }
        let result = (|| {
            let [id] = face_sources[index].as_ref() else {
                return Err(
                    "Emission sources require one original contributor per emitted face".into(),
                );
            };
            let &(owner, side, entity) = owners
                .get(id)
                .ok_or("Emission source has no admitted original brush owner")?;
            if entity != scope.entity {
                return Err("Emission face disagrees with its original model scope".into());
            }
            let original_name = material_name(&map.materials.get(side.material).name)?;
            let declaration = declarations
                .file
                .materials
                .get(&original_name)
                .ok_or("Emission source material changed from its original contributor")?;
            if declarations.sides.get(id).map(|side| side.declaration) != Some(declaration.id)
                || face.dispinfo >= 0
            {
                return Err("Emission face lost its admitted original source".into());
            }
            if side.plane != usize::from(face.plane) || face.side != (face.plane & 1) as u8 {
                return Err(
                    "Emission source does not retain its exact outward plane identity".into(),
                );
            }
            if declarations.exact_enabled && face.primitive_count != 0 {
                return Err("Exact emission sources require the ordinary native surface fan without primitive overrides".into());
            }
            if map.brushes[owner].contents & source_formats::bsp::contents::SOLID == 0 {
                return Err(
                    "Emission source owner is missing from the ordinary solid shadow scope".into(),
                );
            }
            let local_plane = map.planes.get(side.plane);
            let plane = scope.pose.plane(map_core::Plane {
                normal: local_plane.normal,
                dist: local_plane.dist,
            });
            let texture = if declaration.textured {
                Some(
                    declarations
                        .textures
                        .get(&declaration.id)
                        .ok_or("Emission source lost its original decoded base texture")?,
                )
            } else {
                None
            };
            let _face_allocation = budget.reserve_bytes(
                face.edge_count as usize
                    * (size_of::<DVec3>()
                        + if texture.is_some() {
                            2 * size_of::<DVec2>() + 2 * size_of::<[DVec2; 3]>()
                        } else {
                            0
                        }),
            )?;
            let mut texture_points = Vec::new();
            budget.consume(face.edge_count as usize)?;
            let points = surfedges
                [face.first_edge as usize..face.first_edge as usize + face.edge_count as usize]
                .iter()
                .map(|edge| {
                    let vertices_on_edge = edges[edge.unsigned_abs() as usize].0;
                    let point = DVec3::from_array(
                        vertices[vertices_on_edge[usize::from(*edge < 0)] as usize].map(f64::from),
                    );
                    if texture.is_some() {
                        texture_points.push(DVec2::from_array(info.texture_vecs.map(|axis| {
                            point.dot(DVec3::new(
                                f64::from(axis[0]),
                                f64::from(axis[1]),
                                f64::from(axis[2]),
                            )) + f64::from(axis[3])
                        })));
                    }
                    if scope.entity == 0 {
                        point
                    } else {
                        scope.pose.point(point)
                    }
                })
                .collect::<Vec<_>>();
            if points.len() < 3
                || points.iter().any(|point| {
                    !point.is_finite() || point.abs().max_element() > crate::map::MAX_COMPILE_COORD
                })
            {
                return Err("Emission source needs at least three finite native vertices within Source coordinate bounds".into());
            }
            let exact_face = if declarations.exact_enabled {
                let certificate = exact::SourceFace::new(&points, plane, budget)?;
                Some(Rc::new(certificate))
            } else {
                None
            };
            let mut triangles = Vec::with_capacity(points.len() - 2);
            let mut texture_triangles = Vec::new();
            let mut face_area = 0.0;
            for (corner, pair) in points[1..].windows(2).enumerate() {
                budget.consume(1)?;
                if let Some(certificate) = &exact_face
                    && !certificate.fan_triangle(corner, budget)?
                {
                    continue;
                }
                let cross = (pair[1] - points[0]).cross(pair[0] - points[0]);
                let area = cross.length() * 0.5;
                if area == 0.0 {
                    if exact_face.is_some() {
                        return Err("Exact emission source loses positive native triangle area in floating evaluation".into());
                    }
                    continue;
                }
                if !area.is_finite() || cross.dot(plane.normal) <= 0.0 {
                    return Err("Emission fan needs finite nondegenerate outward triangles".into());
                }
                stats.source_triangles += 1;
                if stats.source_triangles > MAX_TRIANGLES {
                    return Err("Emission exceeds 262144 native source triangles".into());
                }
                stats.source_area += area;
                face_area += area;
                triangles.push([points[0], pair[1], pair[0]]);
                if texture.is_some() {
                    texture_triangles.push([
                        texture_points[0],
                        texture_points[corner + 2],
                        texture_points[corner + 1],
                    ]);
                }
            }
            if declarations.exact_enabled {
                let mut matching = false;
                for hull in shadows.objects() {
                    budget.consume(1 + hull.planes.len())?;
                    if hull.source.as_ref().is_some_and(|source| {
                        source.brush == owner
                            && source
                                .sides
                                .iter()
                                .zip(&hull.planes)
                                .any(|(identity, actual)| {
                                    identity.side == Some(*id)
                                        && identity.plane == side.plane
                                        && actual.normal == plane.normal
                                        && actual.dist == plane.dist
                                })
                    }) {
                        if matching {
                            return Err(
                                "Exact emission source has ambiguous prepared hull ownership"
                                    .into(),
                            );
                        }
                        matching = true;
                    }
                }
                if !matching {
                    return Err(
                        "Exact emission source lost its original prepared hull and side equation"
                            .into(),
                    );
                }
            }
            if triangles.is_empty() {
                return Err("Emission source has no positive native area".into());
            }
            if !stats.source_area.is_finite() {
                return Err("Emission source area overflow".into());
            }
            let fragments = if let Some(texture) = texture {
                stats.textured_source_faces += 1;
                if exact_face
                    .as_ref()
                    .is_some_and(|certificate| !certificate.planar())
                {
                    partition_native_fan(
                        texture,
                        triangles,
                        &texture_triangles,
                        plane,
                        &mut texture_work,
                        budget,
                        &mut allocation,
                    )?
                } else {
                    texture::partition(
                        texture,
                        triangles,
                        &texture_triangles,
                        &mut texture_work,
                        budget,
                        &mut allocation,
                    )?
                }
            } else {
                texture_work.triangles(triangles.len())?;
                BTreeMap::from([([255; 3], triangles)])
            };
            let generated_partition = texture.is_some_and(|texture| texture.rectangles() != 1);
            if generated_partition
                && let Some(certificate) = &exact_face
                && certificate.planar()
                && !certificate.supports_retained_plane()
            {
                certify_source_partition(certificate, &points, &fragments, budget)?;
            }
            let location = source_location(instances, map.brushes[owner].id, *id);
            if declaration.textured {
                allocation.grow(
                    budget,
                    fragments.len() * (size_of::<Source>() * 2 + location.len() + 128),
                )?;
            }
            let material = if declarations.native_enabled {
                let bytes = original_name
                    .len()
                    .checked_add(2 * size_of::<usize>())
                    .ok_or("Native emission material metadata size overflow")?;
                allocation.grow(budget, bytes)?;
                let _copy_allocation = budget.reserve_bytes(original_name.len())?;
                budget.consume(original_name.len().div_ceil(64) * 2)?;
                let mut material = String::new();
                material
                    .try_reserve_exact(original_name.len())
                    .map_err(|_| "Native emission source material cannot be allocated")?;
                material.push_str(&original_name);
                Some(Arc::<str>::from(material))
            } else {
                None
            };
            for (rgb, triangles) in fragments {
                if declarations.exact_enabled && texture.is_some() {
                    let certificate = exact_face
                        .as_ref()
                        .ok_or("Exact emission source lost its native face certificate")?;
                    if certificate.planar() {
                        if certificate.supports_retained_plane() {
                            for &triangle in &triangles {
                                exact::source_support(triangle, plane, budget)?;
                            }
                        } else if !generated_partition {
                            for &triangle in &triangles {
                                certificate.support(triangle, budget)?;
                            }
                        }
                    }
                }
                let radiance = declaration.channels.map(|value| {
                    let value = value.unwrap_or(DVec3::ZERO);
                    if declaration.textured {
                        value * rgb_to_linear(DVec3::from_array(rgb.map(f64::from)))
                    } else {
                        value
                    }
                });
                let area = if texture.is_some_and(|texture| texture.rectangles() != 1) {
                    let mut area = 0.0;
                    for triangle in &triangles {
                        budget.consume(1)?;
                        area += (triangle[1] - triangle[0])
                            .cross(triangle[2] - triangle[0])
                            .length()
                            * 0.5;
                    }
                    area
                } else {
                    face_area
                };
                for (channel, radiance) in radiance.into_iter().enumerate() {
                    let flux =
                        DVec3::from_array(stats.channel_flux[channel]) + radiance * (PI * area);
                    if !flux.is_finite() {
                        return Err(
                            "Material emission source power overflows finite RGB flux".into()
                        );
                    }
                    stats.channel_flux[channel] = flux.to_array();
                }
                sources.push(Source {
                    location: location.clone(),
                    face: index,
                    material: material.clone(),
                    texinfo: face.texinfo as usize,
                    world_plane: (scope.entity == 0).then_some(side.plane),
                    triangles,
                    radiance,
                    exact_face: exact_face.clone(),
                    boundary: SourceBoundary {
                        plane: side.plane,
                        equation: plane,
                        sides: Arc::from([*id]),
                        owners: vec![owner],
                    },
                });
            }
            stats.source_faces += 1;
            Ok::<(), String>(())
        })();
        result
            .map_err(|error| format!("Material emission face:{index} material {name}: {error}"))?;
    }
    stats.integration_triangles = texture_work.triangles;
    budget.consume(0)?;
    Ok(Prepared {
        sources,
        cutouts,
        stats,
        cells: std::array::from_fn(|_| Cell::new(0)),
        rays: std::array::from_fn(|_| Cell::new(0)),
        native_enabled: declarations.native_enabled,
        exact_enabled: declarations.exact_enabled,
        native_surface_lights: std::array::from_fn(|_| Cell::new(0)),
        maximum_conversion_error: Cell::new(0.0),
        total_conversion_error: Cell::new(0.0),
        native_integration_cells: std::array::from_fn(|_| Cell::new(0)),
        rational_integration_cells: std::array::from_fn(|_| Cell::new(0)),
        rational_numeric_work: std::array::from_fn(|_| Cell::new(0)),
        maximum_rational_error: std::array::from_fn(|_| Cell::new(0.0)),
        total_rational_error: std::array::from_fn(|_| Cell::new(0.0)),
        maximum_integral_error: std::array::from_fn(|_| Cell::new(0.0)),
        total_integral_error: std::array::from_fn(|_| Cell::new(0.0)),
        _allocation: allocation,
    })
}

fn certify_source_partition(
    certificate: &exact::SourceFace,
    points: &[DVec3],
    fragments: &SourceFragments,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    budget.consume(fragments.len())?;
    let triangle_count = fragments.values().try_fold(0usize, |count, triangles| {
        count
            .checked_add(triangles.len())
            .filter(|count| *count <= MAX_TRIANGLES)
            .ok_or("Exact emission partition exceeds 262144 source triangles")
    })?;
    certificate.partition(
        points,
        fragments.values().flatten().copied(),
        triangle_count,
        budget,
    )
}

fn partition_native_fan(
    texture: &texture::Texture,
    triangles: Vec<[DVec3; 3]>,
    coordinates: &[[DVec2; 3]],
    plane: map_core::Plane,
    counters: &mut texture::Counters,
    budget: &mut Budget<'_>,
    allocation: &mut Allocation,
) -> Result<SourceFragments, String> {
    if triangles.len() != coordinates.len() {
        return Err("Texture emission source lost its native texture coordinates".into());
    }
    let mut fragments = BTreeMap::new();
    for (triangle, coordinates) in triangles.into_iter().zip(coordinates) {
        budget.consume(1)?;
        let winding = [triangle[0], triangle[2], triangle[1]];
        let certificate = exact::SourceFace::new(&winding, plane, budget)?;
        allocation.grow(budget, size_of::<[DVec3; 3]>())?;
        let partition = texture::partition(
            texture,
            vec![triangle],
            std::slice::from_ref(coordinates),
            counters,
            budget,
            allocation,
        )?;
        certify_source_partition(&certificate, &winding, &partition, budget)?;
        for (rgb, mut pieces) in partition {
            budget.consume(1)?;
            match fragments.entry(rgb) {
                Entry::Vacant(entry) => {
                    allocation.grow(budget, 256)?;
                    entry.insert(pieces);
                }
                Entry::Occupied(entry) => {
                    budget.consume(pieces.len())?;
                    let group = entry.into_mut();
                    let required = group
                        .len()
                        .checked_add(pieces.len())
                        .filter(|count| *count <= MAX_TRIANGLES)
                        .ok_or("Exact emission partition exceeds 262144 source triangles")?;
                    if required > group.capacity() {
                        let additional_bytes = (required - group.capacity())
                            .checked_mul(size_of::<[DVec3; 3]>())
                            .ok_or("Exact emission partition allocation overflow")?;
                        let _reallocation = budget.reserve::<[DVec3; 3]>(group.capacity())?;
                        allocation.grow(budget, additional_bytes)?;
                        group
                            .try_reserve_exact(required - group.len())
                            .map_err(|_| "Exact emission partition cannot be allocated")?;
                    }
                    group.append(&mut pieces);
                }
            }
        }
    }
    Ok(fragments)
}

#[allow(clippy::too_many_arguments)]
fn admit_exact_providers(
    declarations: &Declarations,
    map: &Map<'_>,
    scopes: &[super::models::Scope],
    fs: &GameFs,
    shadows: &ShadowIndex<Occluder>,
    model_shadows: &[Option<ShadowIndex<Occluder>>],
    terrain_shadows: &ShadowIndex<TerrainTriangle>,
    prop_shadows: &ShadowIndex<super::props::PropTriangle>,
    instances: &crate::instances::Prepared<'_>,
    budget: &mut Budget<'_>,
) -> Result<cutout::Cache, String> {
    let mut cutouts = cutout::Cache::new(budget)?;
    let mut assets = super::props::Assets::for_brushes(fs, &declarations.sources);
    let mut checked = BTreeSet::new();
    let mut checked_allocation = budget.reserve_bytes(0)?;
    for index in std::iter::once(shadows).chain(model_shadows.iter().flatten()) {
        budget.consume(0)?;
        for hull in index.objects() {
            budget.consume(1 + hull.planes.len())?;
            let source = hull
                .source
                .as_ref()
                .ok_or("Exact emission hull has no original brush identity")?;
            let brush = map
                .brushes
                .get(source.brush)
                .ok_or("Exact emission hull references a missing original brush")?;
            let result = (|| {
                let alpha = hull
                    .optical
                    .as_ref()
                    .is_some_and(|optical| optical.faces.iter().any(Option::is_some));
                let contents = brush.contents & !bsp::contents::DETAIL;
                let ordinary = contents == bsp::contents::SOLID;
                let textured = alpha
                    && contents
                        & !(bsp::contents::SOLID
                            | bsp::contents::WINDOW
                            | bsp::contents::TRANSLUCENT)
                        == 0
                    && contents & (bsp::contents::SOLID | bsp::contents::WINDOW) != 0;
                if (!ordinary && !textured) || hull.sky.iter().any(|sky| *sky) {
                    return Err("Exact emission visibility requires ordinary opaque or admitted texture-shadow original hulls; sky and other contents are unsupported".into());
                }
                if !(4..=exact::MAX_HULL_PLANES).contains(&hull.planes.len())
                    || source.sides.len() != hull.planes.len()
                {
                    return Err(
                        "Exact emission visibility requires 4 to 128 original hull planes".into(),
                    );
                }
                budget.consume(scopes.len())?;
                let scope = scopes
                    .iter()
                    .find(|scope| scope.entity == brush.entity)
                    .ok_or("Exact emission hull lost its admitted model scope")?;
                let entity = map
                    .entities
                    .get(brush.entity)
                    .ok_or("Exact emission hull has no original entity")?;
                budget.consume(entity.brushes.len())?;
                if !entity.brushes.contains(&source.brush) {
                    return Err("Exact emission hull lost its original entity ownership".into());
                }
                budget.consume(brush.sides.len())?;
                let mut interior = DVec3::ZERO;
                let mut vertices = 0usize;
                let mut originals = brush.sides.iter().filter(|side| !side.bevel);
                for (face_index, (identity, plane)) in
                    source.sides.iter().zip(&hull.planes).enumerate()
                {
                    budget.consume(1)?;
                    let original = originals
                        .next()
                        .ok_or("Exact emission hull original plane count changed")?;
                    let original_plane = map.planes.get(original.plane);
                    let expected = scope.pose.plane(map_core::Plane {
                        normal: original_plane.normal,
                        dist: original_plane.dist,
                    });
                    if identity.plane != original.plane
                        || identity.side.is_none()
                        || identity.side != original.source_id
                        || plane.normal != expected.normal
                        || plane.dist != expected.dist
                    {
                        return Err(
                            "Exact emission hull lost its original side, plane or final pose"
                                .into(),
                        );
                    }
                    let winding = original
                        .winding
                        .as_ref()
                        .ok_or("Exact emission hull lost its original face winding")?;
                    budget.consume(winding.0.len())?;
                    vertices = vertices
                        .checked_add(winding.0.len())
                        .ok_or("Exact emission hull interior count overflow")?;
                    for &point in &winding.0 {
                        interior += point;
                    }
                    if let Some(face) = hull
                        .optical
                        .as_ref()
                        .and_then(|optical| optical.faces.get(face_index))
                        .and_then(Option::as_ref)
                    {
                        cutouts.admit(face.exact_mapping().0, budget)?;
                    } else {
                        admit_opaque_material(
                            original.material,
                            map,
                            &mut assets,
                            &mut checked,
                            &mut checked_allocation,
                            budget,
                        )?;
                    }
                }
                if originals.next().is_some() || vertices == 0 {
                    return Err(
                        "Exact emission hull lost its complete original face geometry".into(),
                    );
                }
                let bounds = exact::closed_hull(
                    &hull.planes,
                    scope.pose.point(interior / vertices as f64),
                    budget,
                )?;
                if alpha {
                    cutouts.admit_hull(hull, bounds, budget)?;
                }
                Ok::<(), String>(())
            })();
            result
                .map_err(|error| format!("Exact material emission solid:{}: {error}", brush.id))?;
        }
    }
    let mut triangles = terrain_shadows.objects().iter().enumerate();
    for (patch, terrain) in map.terrains.iter().enumerate() {
        budget.consume(1)?;
        let result = (|| {
            let alpha = triangles
                .clone()
                .next()
                .and_then(|(_, provider)| provider.exact_alpha())
                .is_some();
            if !alpha && terrain.info.contents & !bsp::contents::DETAIL != bsp::contents::SOLID {
                return Err(
                    "Exact emission visibility requires ordinary opaque terrain contents".into(),
                );
            }
            if !alpha {
                admit_opaque_material(
                    terrain.material,
                    map,
                    &mut assets,
                    &mut checked,
                    &mut checked_allocation,
                    budget,
                )?;
            }
            for triangle in 0..terrain.indices.len() {
                budget.consume(4)?;
                let (slot, provider) = triangles
                    .next()
                    .ok_or("Exact emission terrain lost an original native triangle")?;
                if provider.source() != (patch, triangle) || provider.event_slot() != slot {
                    return Err(
                        "Exact emission terrain lost its original patch or triangle identity"
                            .into(),
                    );
                }
                if let Some(face) = provider.exact_alpha() {
                    cutouts.admit(face.exact_mapping().0, budget)?;
                }
                exact::admit_triangle(provider.positions(), budget)?;
                let (mins, maxs) = provider.bounds();
                if !mins.is_finite()
                    || !maxs.is_finite()
                    || !mins.cmple(maxs).all()
                    || provider.positions().iter().any(|point| {
                        !point.is_finite() || !mins.cmple(*point).all() || !point.cmple(maxs).all()
                    })
                {
                    return Err(
                        "Exact emission terrain bounds do not enclose its actual native triangle"
                            .into(),
                    );
                }
            }
            Ok::<(), String>(())
        })();
        result.map_err(|error| {
            format!(
                "Exact material emission {}: {error}",
                source_location(instances, terrain.solid, terrain.side)
            )
        })?;
    }
    if triangles.next().is_some() {
        return Err("Exact emission terrain index has no original native triangle identity".into());
    }
    for provider in prop_shadows.objects() {
        budget.consume(4)?;
        let points = provider.exact_positions()?;
        if let Some((material, _)) = provider.exact_alpha() {
            cutouts.admit(material, budget)?;
        }
        exact::admit_triangle(points, budget).map_err(|message| {
            let primitive = provider.primitive();
            format!(
                "Exact emission native prop ordinal:{} triangle:{}: {message}",
                primitive.owner, primitive.triangle
            )
        })?;
        let (mins, maxs) = provider.bounds();
        if !mins.is_finite()
            || !maxs.is_finite()
            || !mins.cmple(maxs).all()
            || points.iter().any(|point| {
                !point.is_finite() || !mins.cmple(*point).all() || !point.cmple(maxs).all()
            })
        {
            let primitive = provider.primitive();
            return Err(format!(
                "Exact emission static-prop {} triangle {} bounds do not enclose its actual mesh geometry",
                primitive.owner, primitive.triangle
            ));
        }
    }
    budget.consume(0)?;
    Ok(cutouts)
}

pub(super) fn admit_opaque_material(
    index: usize,
    map: &Map<'_>,
    assets: &mut super::props::Assets<'_, '_>,
    checked: &mut BTreeSet<usize>,
    allocation: &mut Allocation,
    budget: &mut Budget<'_>,
) -> Result<(), String> {
    let material = map.materials.get(index);
    budget.consume(1 + material.name.len().div_ceil(64))?;
    if !crate::instances::brush_models::ordinary(material) {
        return Err(format!(
            "Surface lighting requires retained ordinary opaque material {}",
            material.name
        ));
    }
    if !checked.contains(&index) {
        allocation.grow(budget, 1024)?;
        let _parsed = budget.reserve_bytes(
            crate::MAX_BRUSH_SHADOW_MATERIAL_BYTES
                * 128
                * (source_formats::vmt::MAX_PATCH_DEPTH + 1),
        )?;
        assets.brush_opaque_material(&material.name, budget)?;
        checked.insert(index);
    }
    Ok(())
}

fn unit(value: DVec3) -> Result<DVec3, String> {
    value
        .try_normalize()
        .filter(|value| value.is_finite())
        .ok_or_else(|| "Emission sample touches an unconditioned source vertex".into())
}

fn clipped(
    points: [DVec3; 3],
    point: DVec3,
    normal: DVec3,
    angular: ReceiverAngularMode,
) -> ([DVec3; 6], usize) {
    let mut result = [DVec3::ZERO; 6];
    let mut count = 0;
    for index in 0..3 {
        let a = points[index];
        let b = points[(index + 1) % 3];
        let da = normal.dot(a - point);
        let db = normal.dot(b - point);
        if matches!(angular, ReceiverAngularMode::IgnoreNormals) || da >= 0.0 {
            result[count] = a;
            count += 1;
        }
        if matches!(angular, ReceiverAngularMode::Normal) && (da >= 0.0) != (db >= 0.0) {
            result[count] = a + (b - a) * (da / (da - db));
            count += 1;
        }
    }
    (result, count)
}

fn weight(points: [DVec3; 3], sample: &Sample) -> Result<f64, String> {
    let source_normal = (points[1] - points[0]).cross(points[2] - points[0]);
    if source_normal.dot(sample.point - points[0]) <= 0.0 {
        return Ok(0.0);
    }
    let (polygon, count) = clipped(points, sample.point, sample.normal, sample.angular);
    if count < 3 {
        return Ok(0.0);
    }
    let mut directions = [DVec3::ZERO; 6];
    for index in 0..count {
        directions[index] = unit(polygon[index] - sample.point)?;
    }
    let value = match sample.angular {
        ReceiverAngularMode::Normal => {
            let mut vector = DVec3::ZERO;
            for index in 0..count {
                let a = directions[index];
                let b = directions[(index + 1) % count];
                let cross = a.cross(b);
                let sine = cross.length();
                let cosine = a.dot(b).clamp(-1.0, 1.0);
                if sine == 0.0 {
                    if cosine < 0.0 {
                        return Err("Emission source angular edge is singular".into());
                    }
                    continue;
                }
                vector += cross * (sine.atan2(cosine) / sine);
            }
            -0.5 * sample.normal.dot(vector)
        }
        ReceiverAngularMode::IgnoreNormals => {
            let a = directions[0];
            let mut angle = 0.0;
            for index in 1..count - 1 {
                let b = directions[index];
                let c = directions[index + 1];
                angle += 2.0
                    * a.dot(b.cross(c))
                        .abs()
                        .atan2(1.0 + a.dot(b) + b.dot(c) + c.dot(a));
            }
            super::IGNORE_NORMALS_FACTOR * angle
        }
    };
    let allowance = ARITHMETIC_OPERATIONS * f64::EPSILON;
    if !value.is_finite() || value < -allowance {
        return Err("Emission finite-cell integral is nonfinite or negative".into());
    }
    Ok(value.max(0.0))
}

fn edge(points: [DVec3; 3], sample: &Sample) -> Result<(usize, f64), String> {
    let mut largest = (0, 1.0);
    for origin in [sample.point, sample.origin] {
        let directions = [
            unit(points[0] - origin)?,
            unit(points[1] - origin)?,
            unit(points[2] - origin)?,
        ];
        for index in 0..3 {
            let cosine = directions[index]
                .dot(directions[(index + 1) % 3])
                .clamp(-1.0, 1.0);
            if cosine < largest.1 {
                largest = (index, cosine);
            }
        }
    }
    Ok(largest)
}

fn split(patch: Patch, edge: usize) -> [Patch; 2] {
    let a = patch.points[edge];
    let b = patch.points[(edge + 1) % 3];
    let c = patch.points[(edge + 2) % 3];
    let middle = (a + b) * 0.5;
    [
        Patch {
            points: [a, middle, c],
            depth: patch.depth + 1,
        },
        Patch {
            points: [middle, b, c],
            depth: patch.depth + 1,
        },
    ]
}

impl Prepared {
    pub(super) fn has_sources(&self) -> bool {
        !self.sources.is_empty()
    }

    pub(super) fn native_enabled(&self) -> bool {
        self.native_enabled
    }

    pub(super) fn native_patch_count(
        &self,
        kind: LightingKind,
        budget: &mut Budget<'_>,
    ) -> Result<usize, String> {
        if !self.native_enabled {
            return Ok(0);
        }
        let channel = usize::from(kind == LightingKind::Hdr);
        let mut count = 0usize;
        budget.consume(0)?;
        for source in &self.sources {
            budget.consume(1)?;
            if source.radiance[channel] == DVec3::ZERO {
                continue;
            }
            count = count
                .checked_add(source.triangles.len())
                .filter(|count| *count <= bsp::MAX_WORLD_LIGHTS)
                .ok_or_else(|| {
                    format!(
                        "Native direct emission {} face:{} exceeds the 8192 world-light limit; reduce emitting source triangles or disable Native direct emission",
                        source.location, source.face
                    )
                })?;
        }
        budget.consume(0)?;
        Ok(count)
    }

    pub(super) fn visit_native_patches(
        &self,
        kind: LightingKind,
        budget: &mut Budget<'_>,
        mut visit: impl FnMut(NativePatch<'_>, &mut Budget<'_>) -> Result<(), String>,
    ) -> Result<(), String> {
        if !self.native_enabled {
            return Ok(());
        }
        let channel = usize::from(kind == LightingKind::Hdr);
        budget.consume(0)?;
        for (source_index, source) in self.sources.iter().enumerate() {
            budget.consume(1)?;
            if source.radiance[channel] == DVec3::ZERO {
                continue;
            }
            let material = source
                .material
                .as_ref()
                .ok_or("Native emission source lost its captured original material")?;
            if source
                .world_plane
                .is_some_and(|plane| plane != source.boundary.plane)
            {
                return Err("Source cluster lost its original world plane identity".into());
            }
            for (triangle, points) in source.triangles.iter().enumerate() {
                budget.consume(1)?;
                visit(
                    NativePatch {
                        face: source.face,
                        material,
                        points,
                        radiance: source.radiance[channel],
                        equation: source.boundary.equation,
                        style: 0,
                        texinfo: source.texinfo,
                        world_plane: source.world_plane,
                    },
                    budget,
                )
                .map_err(|error| {
                    format!(
                        "Native direct emission {} face:{} source:{source_index} triangle:{triangle}: {error}",
                        source.location, source.face
                    )
                })?;
            }
        }
        budget.consume(0)
    }

    pub(super) fn set_native_surface_lights(
        &self,
        kind: LightingKind,
        count: usize,
    ) -> Result<(), String> {
        if count > bsp::MAX_WORLD_LIGHTS || (!self.native_enabled && count != 0) {
            return Err("Native emission count disagrees with its admitted policy or limit".into());
        }
        self.native_surface_lights[usize::from(kind == LightingKind::Hdr)].set(count);
        Ok(())
    }

    pub(super) fn stats(&self) -> MaterialEmissionStats {
        let mut stats = self.stats.clone();
        stats.channel_cells = self.cells.each_ref().map(Cell::get);
        stats.channel_rays = self.rays.each_ref().map(Cell::get);
        stats.native_surface_lights = self.native_surface_lights.each_ref().map(Cell::get);
        stats.maximum_visibility_conversion_error = self.maximum_conversion_error.get();
        stats.total_visibility_conversion_error = self.total_conversion_error.get();
        stats.channel_native_integration_cells =
            self.native_integration_cells.each_ref().map(Cell::get);
        stats.channel_rational_integration_cells =
            self.rational_integration_cells.each_ref().map(Cell::get);
        stats.channel_rational_numeric_work = self.rational_numeric_work.each_ref().map(Cell::get);
        stats.channel_maximum_rational_integral_error =
            self.maximum_rational_error.each_ref().map(Cell::get);
        stats.channel_total_rational_integral_error =
            self.total_rational_error.each_ref().map(Cell::get);
        stats.channel_maximum_visibility_integral_error =
            self.maximum_integral_error.each_ref().map(Cell::get);
        stats.channel_total_visibility_integral_error =
            self.total_integral_error.each_ref().map(Cell::get);
        stats
    }

    fn gather_exact(
        &self,
        channel: usize,
        sample: &Sample,
        context: Context<'_>,
        budget: &mut Budget<'_>,
    ) -> Result<DVec3, String> {
        budget.consume(0)?;
        exact::receiver_normal(sample.normal, budget)?;
        for index in std::iter::once(context.shadows).chain(context.model) {
            for hull in index.objects() {
                budget.consume(1 + hull.planes.len())?;
            }
        }
        let mut total = DVec3::ZERO;
        let mut conversion_error = 0.0;
        let mut rational_error = 0.0;
        let mut integral_error = 0.0;
        let mut used_rational = false;
        let mut visited = 0usize;
        for source in &self.sources {
            budget.consume(1)?;
            if sample.face == Some(source.face) || source.radiance[channel] == DVec3::ZERO {
                continue;
            }
            let result = (|| {
                let certificate = source
                    .exact_face
                    .as_ref()
                    .ok_or("Exact emission source lost its native face certificate")?;
                if certificate.planar()
                    && certificate.front(sample.point, budget)? != Ordering::Greater
                {
                    return Ok(DVec3::ZERO);
                }
                let mut integral = DVec3::ZERO;
                let mut source_has_rational = false;
                for &triangle in &source.triangles {
                    if !certificate.planar()
                        && exact::triangle_front(triangle, sample.point, budget)?
                            != Ordering::Greater
                    {
                        continue;
                    }
                    let mut visibility = exact::Visibility::new(triangle, sample.origin, budget)?;
                    for index in std::iter::once(context.shadows).chain(context.model) {
                        for hull in index.objects() {
                            budget.consume(1)?;
                            visibility.subtract_hull(
                                hull,
                                self.cutouts
                                    .as_ref()
                                    .ok_or("Exact emission lost its admitted masks")?,
                                budget,
                            )?;
                        }
                    }
                    budget.consume(triangle.len() + 1)?;
                    let (mins, maxs) = triangle
                        .iter()
                        .fold((sample.origin, sample.origin), |(mins, maxs), &point| {
                            (mins.min(point), maxs.max(point))
                        });
                    {
                        let work = RefCell::new(&mut *budget);
                        let enumeration = context.terrain.visit_bounds(
                            mins,
                            maxs,
                            &mut |amount| work.borrow_mut().consume(amount),
                            &mut |_, provider| {
                                visibility.subtract_terrain(
                                    provider,
                                    self.cutouts
                                        .as_ref()
                                        .ok_or("Exact emission lost its masks")?,
                                    &mut work.borrow_mut(),
                                )?;
                                Ok(ControlFlow::Continue(()))
                            },
                        )?;
                        if enumeration.is_break() {
                            return Err(
                                "Exact emission terrain enumeration did not complete".into()
                            );
                        }
                        let enumeration = context.props.visit_bounds(
                            mins,
                            maxs,
                            &mut |amount| work.borrow_mut().consume(amount),
                            &mut |_, provider| {
                                work.borrow_mut().consume(1)?;
                                if !provider.owned_by(context.skip_owner)
                                    && Some(provider.primitive()) != sample.receiving_triangle
                                {
                                    let result = if let Some((material, coordinates)) =
                                        provider.exact_alpha()
                                    {
                                        visibility.subtract_masked_triangle(
                                            provider.exact_positions()?,
                                            coordinates,
                                            material,
                                            self.cutouts
                                                .as_ref()
                                                .ok_or("Exact emission lost its masks")?
                                                .get(material)?,
                                            &mut work.borrow_mut(),
                                        )
                                    } else {
                                        visibility.subtract_triangle(
                                            provider.exact_positions()?,
                                            &mut work.borrow_mut(),
                                        )
                                    };
                                    let primitive = provider.primitive();
                                    result.map_err(|error| {
                                        format!(
                                            "Exact emission prop ordinal:{} triangle:{}: {error}",
                                            primitive.owner, primitive.triangle
                                        )
                                    })?;
                                }
                                Ok(ControlFlow::Continue(()))
                            },
                        )?;
                        if enumeration.is_break() {
                            return Err(
                                "Exact emission static-prop enumeration did not complete".into()
                            );
                        }
                    }
                    match visibility.finish(sample, MAX_CELLS - visited, budget)? {
                        exact::Integration::Native(fragments) => {
                            conversion_error = add_error_bound(
                                conversion_error,
                                fragments.conversion_error_upper,
                            )?;
                            integral_error =
                                add_error_bound(integral_error, fragments.conversion_error_upper)?;
                            for fragment in &fragments.triangles {
                                budget.consume(64)?;
                                visited = visited.checked_add(1).filter(|count|*count<=MAX_CELLS)
                                    .ok_or("Exact emission visibility exceeds 262144 receiver integration cells")?;
                                add_cell_count(&self.cells[channel], 1)?;
                                add_cell_count(&self.native_integration_cells[channel], 1)?;
                                let value = weight(fragment.points, sample)?
                                    * fragment.coverage.visibility();
                                if source_has_rational {
                                    let rounding = add_rational_integral(
                                        &mut integral,
                                        value,
                                        &self.rational_numeric_work[channel],
                                        budget,
                                    )?;
                                    rational_error = add_error_bound(rational_error, rounding)?;
                                    integral_error = add_error_bound(integral_error, rounding)?;
                                } else {
                                    integral += value;
                                }
                            }
                        }
                        exact::Integration::Rational {
                            value,
                            error_upper,
                            cells,
                            numeric_work,
                        } => {
                            source_has_rational = true;
                            used_rational = true;
                            visited = visited.checked_add(cells).filter(|count|*count<=MAX_CELLS)
                                .ok_or("Exact emission visibility exceeds 262144 receiver integration cells")?;
                            add_cell_count(&self.cells[channel], cells)?;
                            add_cell_count(&self.rational_integration_cells[channel], cells)?;
                            add_cell_count(&self.rational_numeric_work[channel], numeric_work)?;
                            let rounding = add_rational_integral(
                                &mut integral,
                                value,
                                &self.rational_numeric_work[channel],
                                budget,
                            )?;
                            let error = add_error_bound(error_upper, rounding)?;
                            rational_error = add_error_bound(rational_error, error)?;
                            integral_error = add_error_bound(integral_error, error)?;
                        }
                    }
                    if integral_error > MAX_EXACT_RECEIVER_ERROR {
                        return Err("Exact emission visibility exceeds its 1e-9 receiver kernel bound from native conversion and rational numerical enclosures".into());
                    }
                }
                Ok::<DVec3, String>(integral)
            })();
            let integral = result.map_err(|error| {
                format!(
                    "Material emission {} face:{} receiver {:#?}: {error}",
                    source.location, source.face, sample.point
                )
            })?;
            total += source.radiance[channel] * (LIGHTMAP_SCALE / PI * integral);
        }
        budget.consume(0)?;
        let accumulated = if conversion_error > 0.0 {
            (self.total_conversion_error.get() + conversion_error).next_up()
        } else {
            self.total_conversion_error.get()
        };
        if !total.is_finite() || total.min_element() < 0.0 || !accumulated.is_finite() {
            return Err("Material emission illumination or conversion accounting overflow".into());
        }
        self.maximum_conversion_error
            .set(self.maximum_conversion_error.get().max(conversion_error));
        self.total_conversion_error.set(accumulated);
        if used_rational {
            budget.consume(RATIONAL_RECEIVER_ACCOUNTING_WORK)?;
            add_cell_count(
                &self.rational_numeric_work[channel],
                RATIONAL_RECEIVER_ACCOUNTING_WORK,
            )?;
        }
        let rational_accumulated =
            add_error_bound(self.total_rational_error[channel].get(), rational_error)?;
        let integral_accumulated =
            add_error_bound(self.total_integral_error[channel].get(), integral_error)?;
        self.maximum_rational_error[channel].set(
            self.maximum_rational_error[channel]
                .get()
                .max(rational_error),
        );
        self.total_rational_error[channel].set(rational_accumulated);
        self.maximum_integral_error[channel].set(
            self.maximum_integral_error[channel]
                .get()
                .max(integral_error),
        );
        self.total_integral_error[channel].set(integral_accumulated);
        Ok(total)
    }

    pub(super) fn gather(
        &self,
        kind: LightingKind,
        sample: Sample,
        context: Context<'_>,
        budget: &mut Budget<'_>,
    ) -> Result<DVec3, String> {
        let channel = usize::from(kind == LightingKind::Hdr);
        budget.consume(2)?;
        budget.clear_emitter();
        let mut sample = sample;
        sample.normal = unit(sample.normal)?;
        if !sample.point.is_finite() || !sample.origin.is_finite() {
            return Err("Emission receiver must be finite".into());
        }
        if self.exact_enabled {
            return self.gather_exact(channel, &sample, context, budget);
        }
        let angle = self.stats.maximum_cell_angle_degrees.to_radians();
        let threshold = angle.cos();
        let boundary_threshold = (angle / BOUNDARY_REFINEMENT).cos();
        let scene = Scene {
            shadows: context.shadows,
            terrain: context.terrain,
            props: context.props,
            model: context.model,
        };
        let mut total = DVec3::ZERO;
        let mut visited = 0usize;
        for source in &self.sources {
            budget.consume(1)?;
            if sample.face == Some(source.face) || source.radiance[channel] == DVec3::ZERO {
                continue;
            }
            let result = (|| {
                let mut integral = DVec3::ZERO;
                for &triangle in &source.triangles {
                    let mut stack = [Patch {
                        points: [DVec3::ZERO; 3],
                        depth: 0,
                    }; MAX_DEPTH + 2];
                    stack[0] = Patch {
                        points: triangle,
                        depth: 0,
                    };
                    let mut pending = 1;
                    while pending > 0 {
                        pending -= 1;
                        let patch = stack[pending];
                        budget.consume(64)?;
                        visited += 1;
                        if visited > MAX_CELLS {
                            return Err("Emission exceeds 262144 cells for one receiver; increase source separation or reduce sampling quality".into());
                        }
                        self.cells[channel].set(
                            self.cells[channel]
                                .get()
                                .checked_add(1)
                                .ok_or("Emission cell count overflow")?,
                        );
                        let cell_weight = weight(patch.points, &sample)?;
                        if cell_weight == 0.0 {
                            continue;
                        }
                        let (longest, cosine) = edge(patch.points, &sample)?;
                        let mut subdivide = cosine < threshold;
                        let mut visibility = DVec3::ZERO;
                        if !subdivide {
                            let mut minimum = DVec3::ONE;
                            let mut maximum = DVec3::ZERO;
                            for weights in SAMPLE_WEIGHTS {
                                budget.consume(16)?;
                                let end = patch
                                    .points
                                    .into_iter()
                                    .zip(weights)
                                    .map(|(point, weight)| point * weight)
                                    .sum::<DVec3>();
                                let error = patch
                                    .points
                                    .into_iter()
                                    .zip(weights)
                                    .map(|(point, weight)| {
                                        source.boundary.equation.distance_to(point).abs()
                                            * weight.abs()
                                    })
                                    .sum::<f64>();
                                self.rays[channel].set(
                                    self.rays[channel]
                                        .get()
                                        .checked_add(1)
                                        .ok_or("Emission ray count overflow")?,
                                );
                                let value = scene.visibility_to_source(
                                    sample.origin,
                                    end,
                                    context.skip_owner,
                                    Some(&source.boundary),
                                    error,
                                    budget,
                                )?;
                                minimum = minimum.min(value);
                                maximum = maximum.max(value);
                                visibility += value / SAMPLE_WEIGHTS.len() as f64;
                            }
                            subdivide = minimum != maximum && cosine < boundary_threshold;
                        }
                        if subdivide {
                            if patch.depth == MAX_DEPTH || pending + 2 > stack.len() {
                                return Err("Emission subdivision cannot reach the selected angular quality within depth 48".into());
                            }
                            let children = split(patch, longest);
                            if children.iter().any(|child| child.points == patch.points) {
                                return Err(
                                    "Emission subdivision lost native coordinate precision".into(),
                                );
                            }
                            stack[pending] = children[1];
                            stack[pending + 1] = children[0];
                            pending += 2;
                        } else {
                            integral += cell_weight * visibility;
                        }
                    }
                }
                Ok::<DVec3, String>(integral)
            })();
            let integral = result.map_err(|error| {
                format!(
                    "Material emission {} face:{} receiver {:#?}: {error}",
                    source.location, source.face, sample.point
                )
            })?;
            total += source.radiance[channel] * (LIGHTMAP_SCALE / PI * integral);
        }
        budget.consume(0)?;
        if !total.is_finite() || total.min_element() < 0.0 {
            return Err("Material emission illumination overflow".into());
        }
        Ok(total)
    }
}
