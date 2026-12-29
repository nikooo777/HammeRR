use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use compiler::{
    CompileContext, Control, FileIdentity, Level, LightingMode, Options, OutputLease, PhysicsMode,
    PostprocessOrder, TerrainLightingNormals, WriteReservation, compile_with_resources_controlled,
    finalize_reflections, instances,
};
use source_formats::fgd::Catalog;
use source_formats::file_publication::{BoundDestination, Policy};
use source_formats::gamefs::GameFs;
use source_formats::vmf::{Vmf, portable};

const MAX_PRINTED_LIGHTING_CONTRIBUTORS: usize = 8;

const USAGE: &str = "usage: hammerr-compile <map.vmf> --game <gameinfo.txt> [--fgd <game.fgd>] [-o <map.bsp>] [--lighting fullbright|direct_ldr|direct_ldr_hdr] [--terrain-lighting-normals authored|native_client] [--physics none|engine] [--postprocess-order lighting_then_physics|physics_then_lighting] [--sky-quality fast|balanced|detailed] [--lighting-work-limit <units>] [--visibility fast|detailed] [--bounces 0..4] [--styled-model-bounces] [--smoothing-angle 0..90] [--pack-sky-assets] [--pack-water-assets] [--pack-static-prop-assets] [--bake-static-prop-vertices] [--reflect-static-props] [--brush-texture-shadows] [--colored-texture-shadows] [--refine-ambient-probes] [--radar-overview off|auto|<ceiling-z>] [--generate-reflections] [--reflection-bounces 1..4] [--reflection-engine-root <directory>] [--reflection-steam-root <directory>]";

fn run(control: &Control) -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut map = None;
    let mut game = None;
    let mut fgd = None;
    let mut destination = None;
    let mut options = Options::default();
    let mut reflection_engine = None;
    let mut reflection_steam = PathBuf::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--generate-reflections") => options.generate_reflections = true,
            Some("--reflection-bounces") => {
                options.reflection_bounces =
                    args.next().ok_or(USAGE)?.to_str().ok_or(USAGE)?.parse()?;
            }
            Some("--radar-overview") => {
                let value = args.next().ok_or(USAGE)?;
                options.radar_overview =
                    compiler::radar::Mode::parse(value.to_str().ok_or(USAGE)?)?;
            }
            Some("--pack-sky-assets") => options.pack_sky_assets = true,
            Some("--pack-water-assets") => options.pack_water_assets = true,
            Some("--pack-static-prop-assets") => options.pack_static_prop_assets = true,
            Some("--bake-static-prop-vertices") => options.bake_static_prop_vertices = true,
            Some("--reflect-static-props") => options.reflect_static_props = true,
            Some("--styled-model-bounces") => options.styled_model_bounces = true,
            Some("--brush-texture-shadows") => options.brush_texture_shadows = true,
            Some("--colored-texture-shadows") => options.colored_texture_shadows = true,
            Some("--refine-ambient-probes") => options.refine_ambient_probes = true,
            Some("--reflection-engine-root") => {
                reflection_engine = Some(PathBuf::from(args.next().ok_or(USAGE)?))
            }
            Some("--reflection-steam-root") => {
                reflection_steam = PathBuf::from(args.next().ok_or(USAGE)?)
            }
            Some("--fgd") => fgd = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("--game") => game = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("-o" | "--output") => destination = Some(PathBuf::from(args.next().ok_or(USAGE)?)),
            Some("--lighting") => {
                let name = args.next().ok_or(USAGE)?;
                options.lighting = LightingMode::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("--terrain-lighting-normals") => {
                let name = args.next().ok_or(USAGE)?;
                options.terrain_lighting_normals =
                    TerrainLightingNormals::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("--sky-quality") => {
                let name = args.next().ok_or(USAGE)?;
                options.sky_quality = compiler::SkyQuality::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("--lighting-work-limit") => {
                let value = args.next().ok_or(USAGE)?;
                let value = value.to_str().ok_or(USAGE)?.parse::<u64>()?;
                options.lighting_work_limit = compiler::validate_lighting_work_limit(value)?;
            }
            Some("--physics") => {
                let name = args.next().ok_or(USAGE)?;
                options.physics = PhysicsMode::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("--postprocess-order") => {
                let name = args.next().ok_or(USAGE)?;
                options.postprocess_order = PostprocessOrder::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("--smoothing-angle") => {
                let value = args.next().ok_or(USAGE)?;
                options.smoothing_angle = value.to_str().ok_or(USAGE)?.parse::<u8>()?;
            }
            Some("--bounces") => {
                let value = args.next().ok_or(USAGE)?;
                options.bounces = value.to_str().ok_or(USAGE)?.parse::<u8>()?;
                if options.bounces > compiler::MAX_LIGHT_BOUNCES {
                    return Err(format!(
                        "Light bounces must be between 0 and {}",
                        compiler::MAX_LIGHT_BOUNCES
                    )
                    .into());
                }
            }
            Some("--visibility") => {
                let name = args.next().ok_or(USAGE)?;
                options.visibility = compiler::VisibilityMode::parse(name.to_str().ok_or(USAGE)?)?;
            }
            Some("-h" | "--help") => {
                println!(
                    "{USAGE}\n\n--reflection-bounces sets the number of reflection generations when --generate-reflections is on. Default 1. Additional generations need bound reflective surfaces and use a fresh private client per channel. Independent of --bounces.\n\n--lighting-work-limit sets one aggregate preparation/LDR/HDR allowance in integer work units. Default {}; range {}..{}. Independent memory, sample and geometry limits still apply.\n\n--bounces keeps direct-only through four style-preserving diffuse bounces for world/model maps and a stored style-0 base for opted-in VHV. Supported point/spot styles remain runtime direct lighting through native WorldLight records. Indexed ambient stays static. Reflected sources include world/terrain and existing eligible stationary Shadows Yes func_brush root/assembled-child models, with admitted opaque and opted-in cutout/fractional/colored materials. Ambient/details keep filtered final-map reception. Required reflectivity providers validate; moving, parented and unrequested brush-model sources remain unavailable. Eligible VHV static-prop sources require Reflect light from static props; other MDL sources remain unavailable. No intrinsic emission or native VRAD parity is implied.\n\n--styled-model-bounces adds style-tagged SURFACE WorldLights. Default off. Requires --lighting direct_ldr or direct_ldr_hdr and --bounces 1..4. Independent of --bake-static-prop-vertices and --reflect-static-props. {}\n\n--brush-texture-shadows enables binary or fractional base-alpha shadows for plain LightmappedGeneric world/detail brush and terrain faces and admitted initial-pose same-model self shadows. Eligible stationary root or child func_brush models with canonical vrad_brush_cast_shadows 1 also cast supported alpha-tested or translucent texture shadows globally. Child effective origins and source initial poses lower before containing transforms; unrequested child cutouts use only applicable same-model baked receiver scopes; malformed request fields still reject. Requires lit mode; default off. Uses nearest mip0 base alpha, native default cutoff (178/255), checked transforms and VTF clamp/repeat. Alpha modulation, blend-shader terrain opacity, unsupported requested materials and model alpha without an applicable baked self-shadow or requested global scope fail. Eligible stationary Shadows Yes root and assembled-child func_brush models also supply reflected radiance from their baked maps; moving, parented and unrequested brush-model sources remain unavailable. Eligible VHV static-prop sources require Reflect light from static props; other MDL sources remain unavailable. Geometry/collision remain unchanged. Limits: 65536 boundary sides, 4096 pixels per axis, 64 MiB alpha, 256 MiB input reads, 64 KiB per VMT and 65536 material lookups; one texture frame/face/depth. Shared lighting work and memory limits also apply.\n\n--colored-texture-shadows tints baked light through the existing supported fractional texture-alpha casters using base RGB decoded with gamma 2.2. Default off; requires --brush-texture-shadows and direct_ldr or direct_ldr_hdr. Invalid combinations reject without enabling prerequisites. White RGB preserves scalar coverage; alpha0 stays clear, alpha255 stays opaque and binary cutouts remain binary. Per-channel byte coverage adds with saturation. The option applies to direct/sky, bounces, probes, detail/VHV and emission. This is HammeRR transport without native VRAD or physical absorption parity. Existing asset, work and memory limits apply.\n\n--bake-static-prop-vertices bakes direct light and up to four bounces from world, terrain and eligible stationary Shadows Yes func_brush maps into admitted static props. Requires lit mode; default off. Stored VHV excludes supported runtime point/spot style terms, which native WorldLight records supply in the game. Editor VHV preview stays static. Selected opaque VertexLitGeneric materials keep their existing policy. Cutouts require a canonical $basetexture and literal $alphatest 1. Optional keys are $alphatestreference (0 to 1, zero or absent uses 0.7), $model 1, $nocull 0/1 and $nodecal 0/1. Patch chains allow eight include edges and at most one basetexture insert or replace per Patch. Deeper edits win within each type; replacements apply after all inserts. All hardware vertices in every draw LOD retain VHV alpha 255. Receiver-only textures are unread unless casting, packing or enabled reflected-source preparation needs them. Packing is optional. Request texture shadows in the model or emission file. Unsupported receivers fail unless explicitly opted out with disablevertexlighting=1.\n\n--reflect-static-props enables reflected style-0 light from eligible baked static props using actual root-LOD triangles, selected skins and UVs, opaque, cutout or translucent materials (translucent sources need texture shadows and self shadows) and generated vertex colors. Default off; requires --bake-static-prop-vertices and direct_ldr or direct_ldr_hdr. Invalid combinations fail without enabling prerequisites. Both channels use the shared zero-to-four previous-depth world/prop bounce snapshots; ambient and details sample final output. Opaque and cutout sources can disable casting or self shadows. Required source reflectivity and texture providers must be available; unsupported providers fail. Runtime direct styles stay separate. Arbitrary model shaders and intrinsic prop emission are unsupported.\n\n--pack-water-assets {}\n\n--pack-static-prop-assets packs original MDL, VVD, DX90 VTX, every declared supported VertexLitGeneric material and basetexture VTF, plus matching PHY only for emitted VPhysics props. Use one base texture for opaque, cutout or translucent materials. Standalone Refract needs $model 1, a $normalmap with alpha, nonzero $refractamount and no baked shadows or vertex lighting. Use forcetextureshadow models/path.mdl in the emission file to request texture shadows on an ordinary model. Supports Patch chains up to eight include edges with one basetexture insert or replace per Patch; every original VMT and declared VTF is retained, including overridden textures. Deeper edits win within each type; replacements apply after all inserts. Supports bounded static MDL 44/48, body 0/root LOD 0, trivial local animation and empty or exact Metal.Medium prop metadata. Missing or unsupported inputs stop publication. Default off; independent of vertex lighting and available in every lighting mode. Requires standard CS:S shaders and surface/prop-data definitions with DX90 or newer at runtime.",
                    compiler::DEFAULT_LIGHTING_WORK_LIMIT,
                    compiler::MIN_LIGHTING_WORK_LIMIT,
                    compiler::MAX_LIGHTING_WORK_LIMIT,
                    compiler::STYLED_MODEL_BOUNCES_DESCRIPTION,
                    compiler::water_assets::PACKING_DESCRIPTION
                );
                let plan = Options::default().postprocess_plan();
                println!(
                    "\n--radar-overview off|auto|<ceiling-z> packs a CS:S overview into the BSP. Auto cuts 64 units above the highest team spawn. Use a whole-number ceiling Z to select a height explicitly. Default off."
                );
                println!(
                    "\n--terrain-lighting-normals defaults to authored. native_client: {}",
                    TerrainLightingNormals::NativeClient.description()
                );
                println!(
                    "\n--postprocess-order controls only the supported lighting/physics sequence; default {}. Disabled phases are skipped, and either phase's failure stops the remaining sequence. {} run before both; {} follows both. No external commands or other stage rearrangement are supported.",
                    PostprocessOrder::default().name(),
                    plan.fixed_before,
                    plan.fixed_after
                );
                return Ok(());
            }
            Some(flag) if flag.starts_with('-') => return Err(USAGE.into()),
            _ if map.is_none() => map = Some(PathBuf::from(arg)),
            _ => return Err(USAGE.into()),
        }
    }
    let map = map.ok_or(USAGE)?;
    let game = game.ok_or(USAGE)?;
    let path = destination.unwrap_or_else(|| map.with_extension("bsp"));
    if path == map
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("bsp"))
    {
        return Err("output must be a .bsp file distinct from the source map".into());
    }
    options.validate()?;
    let source = BoundDestination::capture(&map, Policy::FollowSource)?;
    let destination = BoundDestination::capture(&path, Policy::ReplaceEntry)?;
    let pointfile = BoundDestination::capture(&path.with_extension("lin"), Policy::ReplaceEntry)?;
    let source_slots = source.claim_slots();
    if [&destination, &pointfile].iter().any(|output| {
        output
            .claim_slots()
            .iter()
            .any(|slot| source_slots.contains(slot))
    }) {
        return Err("BSP and pointfile outputs must be distinct from the source map".into());
    }
    let source_bytes = source
        .read_existing_bounded(portable::MAX_VMF_BYTES as u64)?
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "source map is missing")
        })?;
    let source_text = String::from_utf8(source_bytes)?;
    let mut vmf = Vmf::parse(&source_text)?;
    let has_instances = instances::requires_source(&vmf);
    if has_instances && vmf.assets.is_some() {
        return Err("Portable sharing of external VMF instances is not yet supported".into());
    }
    let guarded = options.requires_guarded_publication_for(&vmf);
    let lease = guarded
        .then(|| OutputLease::acquire(&path, control))
        .transpose()?;
    let pointfile_lease = guarded
        .then(|| OutputLease::acquire(pointfile.physical_path(), control))
        .transpose()?;
    let source_identity = (guarded && !has_instances)
        .then(|| FileIdentity::capture(&map, control))
        .transpose()?;
    let reservation = WriteReservation::for_destinations(destination, pointfile, control)?;
    let path = lease
        .as_ref()
        .map(|lease| lease.path().to_path_buf())
        .unwrap_or(path);
    if let Some(identity) = &source_identity {
        identity.verify_bytes(source_text.as_bytes())?;
        identity.verify(control)?;
    }
    let mut definitions = fgd
        .map(|path| Catalog::load_controlled(&path, &mut || control.checkpoint()))
        .transpose()?;
    let source_context = if has_instances {
        let location = match definitions.take() {
            Some(catalog) => {
                instances::SourceLocation::capture_with_definitions(&map, catalog.into())?
            }
            None => instances::SourceLocation::capture(&map)?,
        };
        Some(location.hydrate(control)?)
    } else {
        None
    };
    if let Some(source) = &source_context {
        source.verify_bytes(source_text.as_bytes())?;
    }
    let base = Arc::new(GameFs::from_gameinfo(game)?);
    let inputs =
        prepare_portable_inputs(&mut vmf, &map, &path, &base, definitions.as_ref(), control)?;
    let fs = base.prepare_map_assets(vmf.assets.as_deref(), || Ok(std::env::temp_dir()))?;
    let context = (options.generate_reflections || options.radar_overview.enabled())
        .then(|| CompileContext::from_output(&path))
        .transpose()?;
    let mut output = compile_with_resources_controlled(
        &vmf,
        &fs,
        options,
        context.as_ref(),
        source_context.as_ref(),
        compiler::CompileResources {
            definitions: definitions.as_ref(),
            ..Default::default()
        },
        control,
    );
    if options.pack_static_prop_assets
        && output.bsp.is_some()
        && output.static_prop_assets.is_none()
    {
        return Err(
            "Static-prop asset packing was requested but no packing plan was produced".into(),
        );
    }
    if options.generate_reflections
        && let Some(context) = &context
        && output.bsp.is_some()
        && !output.report.has_errors()
    {
        let environment =
            native_runtime::resolve_environment(&native_runtime::CaptureEnvironment {
                engine_root: reflection_engine.unwrap_or_else(|| fs.base_dir.clone()),
                steam_root: reflection_steam,
                mounts: fs
                    .mounts
                    .iter()
                    .map(|mount| native_runtime::ContentMount {
                        ids: mount.ids.clone(),
                        path: mount.mount.location().to_path_buf(),
                    })
                    .collect(),
            })?;
        output = finalize_reflections(output, context, &fs, &environment, control)?;
    }
    for diagnostic in &output.report.diagnostics {
        let level = match diagnostic.level {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        };
        let object = diagnostic.object.as_deref().unwrap_or("map");
        eprintln!("{level}: {object}: {}", diagnostic.message);
    }
    if let Some(progress) = &output.stats.lighting_progress {
        print_lighting_progress(progress);
    }
    println!(
        "Postprocess plan: {}",
        output.stats.postprocess.plan.summary
    );
    for execution in &output.stats.postprocess.stages {
        println!(
            "Postprocess {}: {}",
            execution.stage.label(),
            execution.status.name()
        );
    }
    let published = if let Some(lease) = &lease {
        if let Some(identity) = &source_identity {
            identity.verify(control)?;
        }
        let prepared = output
            .prepare_write_reserved(reservation, control)?
            .ok_or("compilation failed; no BSP written")?;
        let assets =
            compiler::asset_sources::capture_output_asset_source_guard(&output, &fs, control)?;
        lease.verify(control)?;
        if let Some(inputs) = &inputs {
            inputs.verify_sources(&base, control)?;
        }
        let validate = || {
            source.verify()?;
            if let Some(identity) = &source_identity {
                identity.verify_metadata()?;
            }
            assets.verify_metadata()?;
            if let Some(inputs) = &inputs {
                inputs.verify_metadata()?;
            }
            Ok(())
        };
        if output.bsp.is_none() && output.leak.is_some() {
            let pointfile = pointfile_lease
                .as_ref()
                .ok_or("Guarded pointfile lease missing")?;
            pointfile.verify(control)?;
            prepared.commit_checked_with(pointfile, control, validate)?
        } else {
            prepared.commit_checked_with(lease, control, validate)?
        }
    } else {
        match output.prepare_write_reserved(reservation, control)? {
            Some(prepared) => {
                source.verify()?;
                prepared.commit(control)?
            }
            None => false,
        }
    };
    if !published {
        return Err("compilation failed; no BSP written".into());
    }
    let stats = &output.stats;
    println!(
        "{}: {} brushes, {} nodes, {} leaves, {} faces, {} models, {} cubemap samples, {} visibility clusters, {} water regions, {} sky-visible clusters in {:.1?}",
        path.display(),
        stats.brushes,
        stats.nodes,
        stats.leaves,
        stats.faces,
        stats.models,
        stats.cubemap_samples,
        stats.clusters,
        stats.water_regions,
        stats.sky_clusters,
        stats.elapsed
    );
    println!(
        "Visibility areas: {} · areaportals: {} · window portals: {} · clip vertices: {}",
        stats.areas, stats.areaportals, stats.areaportal_windows, stats.areaportal_vertices
    );
    println!(
        "Occluders: {} · polygons: {} · vertex references: {}",
        stats.occluders, stats.occluder_polygons, stats.occluder_vertex_refs
    );
    if let Some(sky) = &stats.sky_assets {
        println!(
            "Packed sky {}: {} · {} asset files · {} asset bytes",
            sky.family, sky.channels, sky.files, sky.asset_bytes
        );
    }
    if let Some(water) = &stats.water_assets {
        println!(
            "Liquid assets: {} materials · {} · {} asset files · {} asset bytes",
            water.roots, water.channels, water.files, water.asset_bytes
        );
    }
    if let Some(props) = &stats.static_prop_assets {
        println!(
            "Static-prop assets: {} models · {} asset files · {} asset bytes",
            props.models, props.files, props.asset_bytes
        );
    }
    if let Some(props) = &stats.prop_vertex_lighting {
        println!(
            "Static-prop vertex lighting: {} props · {} meshes · {} vertices · {} LDR bytes · {} HDR bytes",
            props.props, props.meshes, props.vertices, props.ldr_bytes, props.hdr_bytes
        );
    }
    println!(
        "Visibility {}: workers {} · {} leaf-cluster pairs removed before authored grouping · {} work units",
        stats.visibility_mode.label(),
        stats.visibility_workers,
        stats.visibility_removed_pairs,
        stats.visibility_work
    );
    println!(
        "Visibility clusters: {} solved · {} emitted · {} helpers · {} groups · {} grouped leaves",
        stats.visibility_solved_clusters,
        stats.clusters,
        stats.viscluster_helpers,
        stats.viscluster_groups,
        stats.viscluster_grouped_leaves
    );
    println!(
        "overlays: {} · face references: {}",
        stats.overlays, stats.overlay_face_refs
    );
    println!(
        "hint surfaces: {} · added splits: {} · work units: {}",
        stats.hint_surfaces, stats.hint_splits, stats.hint_work
    );
    let ldr_prefix = if stats.hdr.is_some() { "LDR " } else { "" };
    println!(
        "Terrain lighting normals: {}",
        stats.terrain_lighting_normals.label()
    );
    if let Some(inputs) = &stats.terrain_normal_inputs {
        println!("Terrain normal inputs: {}", serde_json::to_string(inputs)?);
    }
    println!(
        "{ldr_prefix}lighting {}: {} baked faces, {} samples, {} light sources, {} bytes",
        stats.lighting_mode.label(),
        stats.lighting_faces,
        stats.lightmap_samples,
        stats.world_lights,
        stats.lighting_bytes
    );
    println!(
        "{ldr_prefix}brush entity lightmaps: {} models · {} faces",
        stats.lit_brush_models, stats.model_lighting_faces
    );
    println!(
        "{ldr_prefix}normal-map lighting: {} faces · {} directional maps",
        stats.bump_faces, stats.bump_lightmaps
    );
    println!(
        "light culling: {} evaluated · {} hidden · {} beyond range · {} lookup work units",
        stats.light_evaluations,
        stats.light_pvs_skipped,
        stats.light_range_skipped,
        stats.light_culling_work
    );
    println!(
        "{ldr_prefix}light styles: {} · styled faces: {} · lightmaps: {} · switched groups: {}",
        stats.light_styles,
        stats.styled_faces,
        stats.light_style_maps,
        stats.switchable_light_groups
    );
    println!(
        "{ldr_prefix}indirect light: {} bounces, {} rays, {} samples lit, {} model faces, {} model samples lit, {} work units",
        stats.bounces,
        stats.bounce_rays,
        stats.bounce_samples,
        stats.model_bounce_faces,
        stats.model_bounce_samples,
        stats.bounce_work
    );
    println!(
        "brush smoothing: {} faces, {} corners, {} work units",
        stats.smoothed_faces, stats.smoothed_corners, stats.normal_work
    );
    println!(
        "{ldr_prefix}model ambient: {} probes, {} bytes",
        stats.ambient_samples, stats.ambient_bytes
    );
    if let Some(hdr) = &stats.hdr {
        println!(
            "HDR lighting: {} faces, {} samples, {} world lights, {} bytes, {} work units",
            hdr.lighting_faces,
            hdr.lightmap_samples,
            hdr.world_lights,
            hdr.lighting_bytes,
            hdr.lighting_work
        );
        println!(
            "HDR styles: {} · styled faces: {} · lightmaps: {} · brush models: {} · model faces: {} · normal-map faces: {} · directional maps: {}",
            hdr.light_styles,
            hdr.styled_faces,
            hdr.light_style_maps,
            hdr.lit_brush_models,
            hdr.model_lighting_faces,
            hdr.bump_faces,
            hdr.bump_lightmaps
        );
        println!(
            "HDR indirect light: {} bounces, {} rays, {} samples lit, {} model faces, {} model samples lit, {} work units",
            hdr.bounces,
            hdr.bounce_rays,
            hdr.bounce_samples,
            hdr.model_bounce_faces,
            hdr.model_bounce_samples,
            hdr.bounce_work
        );
        println!(
            "HDR model ambient: {} probes, {} bytes · native map data: {}",
            hdr.ambient_samples,
            hdr.ambient_bytes,
            if hdr.map_data_present {
                "HDR data ready"
            } else {
                "HDR unavailable: incomplete map data"
            }
        );
    }
    println!(
        "static props: {}, model assets: {}, leaf references: {}",
        stats.static_props, stats.static_prop_models, stats.static_prop_leaf_refs
    );
    println!(
        "detail props: {}, model assets: {}, sprite entries: {} (unbaked lighting)",
        stats.detail_props, stats.detail_prop_models, stats.detail_prop_sprites
    );
    println!(
        "static-prop mesh shadows: {} props, {} models, {} triangles, {} disabled, {} preparation work units; {} alpha-texture triangles, {} materials, {} textures, {} decoded alpha bytes",
        stats.prop_shadow_props,
        stats.prop_shadow_models,
        stats.prop_shadow_triangles,
        stats.prop_shadow_disabled,
        stats.prop_shadow_work,
        stats.prop_shadow_alpha_triangles,
        stats.prop_shadow_alpha_materials,
        stats.prop_shadow_alpha_textures,
        stats.prop_shadow_alpha_bytes
    );
    println!(
        "terrain: {} surfaces, {} vertices, {} triangles, {} neighbor pairs",
        stats.displacements,
        stats.displacement_vertices,
        stats.displacement_triangles,
        stats.displacement_neighbor_pairs
    );
    println!(
        "physics {}: {} models, {} bodies, {} convexes, {} fluid regions, {} terrain triangles, {} bytes",
        stats.physics_mode.label(),
        stats.physics_models,
        stats.physics_solids,
        stats.physics_convexes,
        stats.physics_fluids,
        stats.physics_mesh_triangles,
        stats.physics_bytes
    );
    Ok(())
}

struct PortableFiles<'a> {
    entries: std::collections::BTreeMap<&'a str, &'a source_formats::bsp::PakEntry>,
    base: &'a std::collections::BTreeSet<String>,
}

impl PortableFiles<'_> {
    fn require(&self, source: impl std::fmt::Display, path: &str) -> Result<(), String> {
        if !self.base.contains(path) && !self.entries.contains_key(path) {
            return Err(format!(
                "{source} needs unlisted {path}. Refresh the portable VMF in HammeRR."
            ));
        }
        Ok(())
    }

    fn verify_references(
        &self,
        vmf: &Vmf,
        definitions: Option<&Catalog>,
        control: &Control,
    ) -> Result<(), String> {
        use compiler::asset_sources::map_references;

        if map_references::world_scripts(vmf).next().is_some() {
            return Err("world vscripts: portable maps cannot include runtime scripts".into());
        }
        let world = map_references::world_files(vmf)?;
        for (key, path) in world.declared {
            self.require(format_args!("World {key}"), &path)?;
        }
        for solid in vmf.solids() {
            control.checkpoint()?;
            for side in &solid.sides {
                let path =
                    portable::asset_path(&source_formats::vmt::material_path(&side.material))
                        .map_err(|e| format!("Brush {} side {}: {e}", solid.id, side.id))?;
                self.require(format_args!("Brush {} side {}", solid.id, side.id), &path)?;
            }
        }
        for entity in &vmf.entities {
            control.checkpoint()?;
            map_references::check_portable_outputs(entity)?;
            let class = entity.classname().unwrap_or_default().to_ascii_lowercase();
            let definition = definitions.and_then(|catalog| catalog.class(&class));
            for path in map_references::entity_materials(entity, &class, &world.atlas)
                .map_err(|error| format!("Entity {} {class}: {error}", entity.id))?
            {
                self.require(format_args!("Entity {} {class}", entity.id), &path)?;
            }
            for (key, value) in entity.properties.iter() {
                if let Some(resource) = map_references::field(&class, key, value, definition)
                    .map_err(|error| format!("Entity {} {key}: {error}", entity.id))?
                    && let Some(path) = resource.path()
                {
                    self.require(format_args!("Entity {} {key}", entity.id), path)?;
                }
            }
        }
        Ok(())
    }

    fn verify_files(
        &self,
        game: &GameFs,
        captured: &compiler::asset_sources::BuildMaterialSources,
        control: &Control,
    ) -> Result<(), String> {
        use source_formats::mdl::{ModelHeader, REQUIRED_MESH};

        let mut checksums = std::collections::BTreeMap::new();
        let mut check_model = |path: &str, bytes: &[u8]| {
            if let Some(stem) = path.strip_suffix(".mdl") {
                let header = ModelHeader::parse(bytes).map_err(|e| format!("{path}: {e}"))?;
                checksums.insert(stem.to_owned(), header.checksum);
                for suffix in REQUIRED_MESH {
                    self.require(path, &format!("{stem}{suffix}"))?;
                }
            } else if let Some(resources) =
                portable::check_model_companion(path, bytes, &checksums)?
            {
                for model in resources.break_models {
                    control.checkpoint()?;
                    self.require(path, &model)?;
                }
            }
            Ok::<_, String>(())
        };
        let official = (!self.base.is_empty())
            .then(|| game.css_base_game())
            .transpose()?;
        let limit = source_formats::bsp::PakLimits::default().max_entry_bytes;
        for headers in [true, false] {
            let in_pass = |path: &str| path.ends_with(".mdl") == headers;
            for entry in self.entries.values().filter(|entry| in_pass(&entry.name)) {
                control.checkpoint()?;
                check_model(&entry.name, &entry.data)?;
            }
            let Some(official) = &official else {
                continue;
            };
            for path in portable::required_base(self.base).filter(|path| in_pass(path)) {
                control.checkpoint()?;
                game.validate_case_identity(path)
                    .map_err(|e| format!("{path}: {e}"))?;
                let winner = captured
                    .read_asset(game, path, limit)
                    .map_err(|e| format!("{path}: {e}"))?
                    .ok_or_else(|| {
                        format!("Portable map requires unavailable base content: {path}")
                    })?;
                let base_bytes = official
                    .read_limited(path, limit)
                    .map_err(|e| format!("{path}: {e}"))?;
                if base_bytes.as_deref() != Some(winner.bytes()) {
                    return Err(format!(
                        "Base content {path} is overridden or missing from the CS:S archives. Refresh the portable VMF in HammeRR."
                    ));
                }
                check_model(path, winner.bytes())?;
            }
        }
        Ok(())
    }
}

fn prepare_portable_inputs(
    vmf: &mut Vmf,
    map: &Path,
    output: &Path,
    game: &GameFs,
    definitions: Option<&Catalog>,
    control: &Control,
) -> Result<Option<compiler::asset_sources::AssetSourceGuard>, String> {
    use source_formats::{
        bsp::{PakArchive, PakEntry},
        particle, sound,
    };
    let Some(assets) = &vmf.assets else {
        return Ok(None);
    };
    let captured = compiler::asset_sources::BuildMaterialSources::portable();
    let files = PortableFiles {
        entries: assets
            .entries()
            .iter()
            .map(|entry| (entry.name.as_str(), entry))
            .collect(),
        base: assets.base_dependencies(),
    };
    files.verify_references(vmf, definitions, control)?;
    files.verify_files(game, &captured, control)?;
    let entry = |path: &str| files.entries.get(path).copied();
    let read = |path: &str, limit: usize| -> Result<Option<Vec<u8>>, String> {
        control.checkpoint()?;
        if let Some(entry) = entry(path) {
            if entry.data.len() > limit {
                return Err(format!("{path} exceeds {limit} bytes"));
            }
            return Ok(Some(entry.data.clone()));
        }
        game.validate_case_identity(path)
            .map_err(|e| format!("{path}: {e}"))?;
        captured
            .read_asset(game, path, limit)
            .map(|asset| asset.map(|a| a.bytes().to_vec()))
            .map_err(|e| format!("{path}: {e}"))
    };
    let mut archive = None;
    let mut base = assets.base_dependencies().clone();
    let level = sound::level_script_path(map)?;
    let mut rebase = |name: fn(&Path) -> Result<String, String>, global: &[String], limit| {
        let source = name(map)?;
        let target = name(output)?;
        if let Some(script) =
            portable::map_script(&source, &target, global, |path| read(path, limit))?
        {
            if entry(&source).is_none() && !base.contains(&source) {
                return Err(format!(
                    "Unlisted map script {source}. Refresh the portable VMF in HammeRR before compiling."
                ));
            }
            if source == level {
                for cue in sound::level_overrides(&source, &script.bytes)? {
                    control.checkpoint()?;
                    for wave in &cue.waves {
                        let path = sound::dependency_path(wave)
                            .map_err(|e| format!("{source} → {}: {e}", cue.name))?;
                        if entry(&path).is_none() && !base.contains(&path) {
                            return Err(format!(
                                "{source} → {}: unlisted wave {path}. Refresh the portable VMF in HammeRR.",
                                cue.name
                            ));
                        }
                    }
                }
            }
            if source == target {
                return Ok(());
            }
            let archive = archive.get_or_insert_with(|| PakArchive {
                entries: assets.entries().to_vec(),
            });
            archive.entries.retain(|e| e.name != source);
            base.remove(&source);
            if entry(&target).is_none() && !base.contains(&target) {
                archive.entries.push(PakEntry {
                    name: target,
                    data: script.bytes,
                });
            }
        }
        Ok::<_, String>(())
    };
    if entry(particle::PACKED_MANIFEST).is_none() {
        rebase(
            particle::map_manifest_path,
            &[],
            particle::MAX_MANIFEST_BYTES,
        )?;
    }
    rebase(sound::level_script_path, &[], sound::MAX_SCRIPT_BYTES)?;
    if portable::uses_soundscapes(vmf, map, |path| entry(path).is_some()) {
        let manifest = sound::SOUNDSCAPE_MANIFEST;
        let bytes = read(manifest, sound::MAX_SCRIPT_BYTES)?
            .ok_or_else(|| format!("Missing {manifest}"))?;
        let text = std::str::from_utf8(&bytes).map_err(|e| format!("{manifest}: {e}"))?;
        let global = sound::soundscape_files(text).map_err(|e| format!("{manifest}: {e}"))?;
        rebase(sound::soundscape_path, &global, sound::MAX_SCRIPT_BYTES)?;
    }
    if let Some(archive) = archive {
        vmf.assets = Some(Arc::new(
            portable::MapAssets::new(archive, base).map_err(|e| e.to_string())?,
        ));
    }
    captured
        .source_guard(game, control)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn print_lighting_progress(progress: &compiler::lighting::LightingProgress) {
    println!(
        "Lighting work: preparation {} · LDR {} · HDR {} · shared {} / {} · {} sampling · {:?}/{:?} · {}",
        progress.preparation_work,
        progress.ldr_work,
        progress.hdr_work,
        progress.work,
        progress.limit,
        progress.sky_quality,
        progress.current_channel,
        progress.current_phase,
        if progress.completed {
            "complete"
        } else {
            "incomplete"
        },
    );
    println!(
        "Lightmap samples: {} completed / {} planned{} · LDR {} / {} · HDR {} / {}",
        progress.lightmap_samples_completed,
        progress.lightmap_samples_planned,
        if progress.lightmap_samples_planned_complete {
            ""
        } else {
            " so far"
        },
        progress.ldr_lightmap_samples_completed,
        progress.ldr_lightmap_samples_planned,
        progress.hdr_lightmap_samples_completed,
        progress.hdr_lightmap_samples_planned,
    );
    for phase in progress.phases.iter().filter(|phase| phase.work != 0) {
        println!(
            "Lighting {:?}/{:?}: {} work · {} / {} samples{}",
            phase.channel,
            phase.phase,
            phase.work,
            phase.samples_completed,
            phase.samples_planned,
            if phase.samples_planned_complete {
                ""
            } else {
                " planned so far"
            },
        );
    }
    let mut contributors = progress.contributors.iter().collect::<Vec<_>>();
    contributors.sort_by_key(|entry| std::cmp::Reverse(entry.work));
    let omitted_work = contributors
        .iter()
        .skip(MAX_PRINTED_LIGHTING_CONTRIBUTORS)
        .map(|entry| entry.work)
        .sum::<u64>();
    if contributors.len() > MAX_PRINTED_LIGHTING_CONTRIBUTORS {
        println!(
            "Lighting contributors: largest {} of {} retained entries; {} work in other retained entries",
            MAX_PRINTED_LIGHTING_CONTRIBUTORS,
            contributors.len(),
            omitted_work,
        );
    }
    for entry in contributors
        .into_iter()
        .take(MAX_PRINTED_LIGHTING_CONTRIBUTORS)
    {
        println!(
            "Lighting contributor entity:{} {} {:?}/{:?}: {} work",
            entry.entity_id, entry.classname, entry.channel, entry.phase, entry.work,
        );
        if let Some(instance) = &entry.instance {
            println!(
                "  instance {}{} · child entity:{} · compiled entity:{}",
                instance.file,
                if instance.file_truncated { "…" } else { "" },
                instance.original_entity_id,
                entry.compiled_entity_id,
            );
        }
    }
    if progress.contributors_truncated {
        println!(
            "Lighting contributor detail truncated; {} work from other contributors",
            progress.other_contributors_work
        );
    }
    println!(
        "Lighting work without a light contributor: {}",
        progress.unattributed_work
    );
}

fn main() -> ExitCode {
    let control = Control::default();
    match run_with_signals(&control) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run_with_signals(control: &Control) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static INTERRUPTED: AtomicBool = AtomicBool::new(false);
        extern "C" fn interrupt(_signal: libc::c_int) {
            INTERRUPTED.store(true, Ordering::Relaxed);
        }
        unsafe {
            libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t);
            libc::signal(libc::SIGTERM, interrupt as *const () as libc::sighandler_t);
        }
        let finished = AtomicBool::new(false);
        struct Finish<'a>(&'a AtomicBool);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !finished.load(Ordering::Relaxed) {
                    if INTERRUPTED.load(Ordering::Relaxed) {
                        let _ = control.cancel();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            });
            let _finish = Finish(&finished);
            run(control)
        })
    }
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    run(control)
}
