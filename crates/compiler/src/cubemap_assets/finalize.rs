use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::Range;

use native_runtime::{
    CaptureChannel, CaptureEnvironment, CaptureObserver, CaptureReceipt, CaptureRequest,
    CaptureSample,
};
use source_formats::bsp::{self, Bsp, PakLimits};
use source_formats::gamefs::GameFs;
use source_formats::vtf::Vtf;

use super::manifest::{invalid, persist_manifest, rebase, validate_cube, validate_sample};
use super::material::ensure_default_unmounted;
use super::*;
use crate::{Control, Diagnostic, Output, Stage};

struct Observer<'a> {
    control: &'a Control,
    offset: usize,
    total: usize,
}

impl CaptureObserver for Observer<'_> {
    fn checkpoint(&mut self) -> io::Result<()> {
        self.control.checkpoint().map_err(io::Error::other)
    }
    fn sample_progress(&mut self, current: usize, _total: usize) {
        self.control
            .reflection_sample_progress(self.offset + current, self.total);
    }
}

pub fn finalize_reflections(
    output: Output,
    context: &CompileContext,
    game: &GameFs,
    environment: &CaptureEnvironment,
    control: &Control,
) -> io::Result<Output> {
    finalize_reflections_with_capture(
        output,
        context,
        game,
        environment,
        control,
        native_runtime::capture,
    )
}

pub fn finalize_reflections_with_capture(
    mut output: Output,
    context: &CompileContext,
    game: &GameFs,
    environment: &CaptureEnvironment,
    control: &Control,
    mut capture: impl FnMut(CaptureRequest, &mut dyn CaptureObserver) -> io::Result<CaptureReceipt>,
) -> io::Result<Output> {
    control.checkpoint().map_err(io::Error::other)?;
    let Some(manifest) = output.cubemap_assets.clone() else {
        return Ok(output);
    };
    if let Some(dependencies) = &output.instance_dependencies {
        dependencies.verify(control)?;
    }
    if manifest.logical_namespace != context.namespace()
        || manifest.namespace != context.namespace()
    {
        return Err(invalid(
            "Reflection finalizer output context does not match the prepared namespace",
        ));
    }
    let original = output
        .bsp
        .as_ref()
        .ok_or_else(|| invalid("Reflection build has no BSP to finalize"))?;
    verify_generated_cubemaps(original, &manifest, control)?;
    if let Some(plan) = &output.water_assets {
        crate::water_assets::verify_packed_water(original, &plan.manifest(), control)?;
        plan.verify_sources(game, control)?;
    }
    if let Some(plan) = &output.static_prop_assets {
        crate::static_prop_assets::verify_packed_static_props(original, &plan.manifest(), control)?;
        plan.verify_sources(game, control)?;
    }
    let source_guard = capture_reflection_source_guard(&manifest, game, control)?;
    if manifest.phase == CubemapAssetPhase::Verified {
        return Ok(output);
    }
    ensure_default_unmounted(game, context.namespace()).map_err(invalid)?;
    let nonce = tempfile::Builder::new()
        .prefix("c")
        .tempfile()?
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .replace('.', "_");
    let private = CompileContext::new(format!("hammerr_capture_{nonce}")).map_err(invalid)?;
    ensure_default_unmounted(game, private.namespace()).map_err(invalid)?;
    let bounces = output.reflection_bounces;
    let feedback = CompileContext::new(format!("hammerr_input_{nonce}")).map_err(invalid)?;
    let mut check = || control.checkpoint().map_err(io::Error::other);
    let pending = original.pak_data_controlled(PakLimits::default(), &mut check)?;
    let (mut request_bsp, targets) = rebase(&original.to_bytes(), &manifest, &private, control)?;
    let mut scene = targets.clone();
    let channels = if manifest.hdr_samples.is_empty() {
        &CaptureChannel::ALL[..1]
    } else {
        super::material::ensure_hdr_default_unmounted(game, context.namespace())
            .map_err(invalid)?;
        super::material::ensure_hdr_default_unmounted(game, private.namespace())
            .map_err(invalid)?;
        &CaptureChannel::ALL[..]
    };
    let mut artifacts = Vec::with_capacity(usize::from(bounces) * channels.len());
    let mut elapsed_ms = 0u64;
    let mut verified = manifest.clone();
    let mut observer = Observer {
        control,
        offset: 0,
        total: manifest.samples.len() * channels.len() * capture_passes(bounces),
    };
    let bsp = output.bsp.as_mut().unwrap();
    for bounce in 1..=bounces {
        control
            .advance(Stage::CaptureReflections)
            .map_err(io::Error::other)?;
        let mut archive = pending.clone();
        verified = manifest.clone();
        for &channel in channels {
            if let Some(dependencies) = &output.instance_dependencies {
                dependencies.verify(control)?;
            }
            source_guard.verify_metadata()?;
            let expected_staging =
                native_runtime::capture_staging_bsp_for_channel(&request_bsp, channel)?;
            let samples = if channel == CaptureChannel::Hdr {
                &targets.hdr_samples
            } else {
                &targets.samples
            };
            let request = CaptureRequest {
                channel,
                feedback_namespace: (bounce > 1).then(|| scene.namespace.clone()),
                environment: environment.clone(),
                bsp: request_bsp.clone(),
                map_name: targets.namespace.clone(),
                samples: samples
                    .iter()
                    .map(|sample| CaptureSample {
                        origin: sample.origin,
                        dimension: sample.edge,
                        texture: sample.texture.clone(),
                        bootstrap_sha256: sample.bootstrap_sha256.clone(),
                    })
                    .collect(),
            };
            let receipt = capture(request, &mut observer).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Reflection bounce {bounce}/{bounces} ({channel:?}): {error}"),
                )
            })?;
            if let Some(dependencies) = &output.instance_dependencies {
                dependencies.verify(control)?;
            }
            source_guard.verify_metadata()?;
            if receipt.channel != channel
                || receipt.feedback_namespace.as_deref()
                    != (bounce > 1).then_some(scene.namespace.as_str())
                || !receipt.verified_controls
                || !receipt.preservation_passed
                || receipt.staged_bsp != expected_staging
            {
                return Err(invalid(
                    "Native reflection capture did not verify the requested channel, inputs, staging, controls and preservation",
                ));
            }
            drop(expected_staging);
            elapsed_ms = elapsed_ms.saturating_add(receipt.elapsed_ms);
            artifacts.push(receipt.artifacts.clone());
            let side_effect = merge_channel(
                &mut archive,
                &mut verified,
                &targets,
                &scene,
                receipt,
                game,
                control,
            )?;
            if let Some(asset) = side_effect {
                output.report.diagnostics.push(Diagnostic::info(format!("HDR capture emitted an additional validated LDR default {} (SHA-256 {}); the published default comes from the LDR capture", asset.path, asset.sha256), None, None));
            }
            observer.offset += samples.len()
                * if bounce == 1 {
                    1
                } else {
                    native_runtime::FEEDBACK_PASSES
                };
            control.reflection_sample_progress(observer.offset, observer.total);
        }
        control
            .advance(Stage::VerifyReflections)
            .map_err(io::Error::other)?;
        verified.phase = CubemapAssetPhase::Verified;
        persist_manifest(&mut archive, &verified)?;
        bsp.set_pak_data_controlled(&archive, PakLimits::default(), &mut check)?;
        drop(archive);
        verify_generated_cubemaps(bsp, &verified, control)?;
        if bounce < bounces {
            drop(request_bsp);
            (request_bsp, scene) =
                feedback_scene(bsp, &verified, &targets, &feedback, game, control)?;
        }
    }
    if let Some(plan) = &output.water_assets {
        crate::water_assets::verify_packed_water(bsp, &plan.manifest(), control)?;
        plan.verify_sources(game, control)?;
    }
    if let Some(plan) = &output.static_prop_assets {
        crate::static_prop_assets::verify_packed_static_props(bsp, &plan.manifest(), control)?;
        plan.verify_sources(game, control)?;
    }
    verify_sources(&verified, game, control)?;
    let channel = if verified.hdr_samples.is_empty() {
        "ldr"
    } else {
        "ldr_hdr"
    };
    let first = artifacts[0].clone();
    let channel_label = if channels.len() == 1 {
        "LDR"
    } else {
        "LDR + HDR"
    };
    output.report.diagnostics.push(Diagnostic::info(format!("Verified {} native {channel_label} reflection samples (bounces: {bounces}), {} material aliases and {} packed bytes in {elapsed_ms} ms; first capture: {}", verified.samples.len(), verified.aliases.len(), bsp.lump(bsp::lump::PAKFILE).data.len(), first.display()), None, None));
    output.stats.reflections = Some(crate::ReflectionStats {
        channel,
        bounces,
        verified_samples: verified.samples.len(),
        material_aliases: verified.aliases.len(),
        packed_bytes: bsp.lump(bsp::lump::PAKFILE).data.len(),
        capture_ms: elapsed_ms,
        artifacts: first,
        capture_artifacts: if artifacts.len() > 1 {
            artifacts
        } else {
            Vec::new()
        },
    });
    output.cubemap_assets = Some(verified);
    Ok(output)
}

// Keep the materials bound to a read-only namespace. The native warm-up pass
// rewrites all samples named after the running map before enabling specular.
fn feedback_scene(
    previous: &Bsp,
    verified: &CubemapAssetManifest,
    targets: &CubemapAssetManifest,
    feedback: &CompileContext,
    game: &GameFs,
    control: &Control,
) -> io::Result<(Vec<u8>, CubemapAssetManifest)> {
    let (bytes, scene) = rebase(&previous.to_bytes(), verified, feedback, control)?;
    let mut check = || control.checkpoint().map_err(io::Error::other);
    let mut staged = Bsp::parse(&bytes)?;
    drop(bytes);
    let mut archive = staged.pak_data_controlled(PakLimits::default(), &mut check)?;
    let input_prefix = format!("materials/maps/{}/", scene.namespace);
    for entry in &archive.entries {
        check()?;
        if entry.name.starts_with(&input_prefix) && game.contains(&entry.name)? {
            return Err(invalid(format!(
                "Reflection input collides with mounted content: {}",
                entry.name
            )));
        }
    }
    for (samples, hdr) in [(&targets.samples, false), (&targets.hdr_samples, true)] {
        for sample in samples {
            check()?;
            let data = if hdr {
                super::hdr::bootstrap_cube(sample.edge)
            } else {
                manifest::bootstrap_cube(sample.edge)
            }
            .map_err(invalid)?;
            if hash(&data) != sample.bootstrap_sha256 || game.contains(&sample.texture)? {
                return Err(invalid(format!(
                    "Cannot stage reflection output {}",
                    sample.texture
                )));
            }
            archive.entries.push(bsp::PakEntry {
                name: sample.texture.clone(),
                data,
            });
        }
    }
    staged.set_pak_data_controlled(&archive, PakLimits::default(), &mut check)?;
    drop(archive);
    verify_generated_cubemaps(&staged, &scene, control)?;
    Ok((staged.to_bytes(), scene))
}

fn merge_channel(
    archive: &mut bsp::PakArchive,
    verified: &mut CubemapAssetManifest,
    private_manifest: &CubemapAssetManifest,
    scene: &CubemapAssetManifest,
    receipt: CaptureReceipt,
    game: &GameFs,
    control: &Control,
) -> io::Result<Option<CubemapSourceAsset>> {
    let baseline = Bsp::parse(&receipt.staged_bsp)?;
    verify_generated_cubemaps(&baseline, scene, control)?;
    let captured_pak = verify_non_pak(&receipt.staged_bsp, &receipt.bsp, &baseline, control)?;
    let mut check = || control.checkpoint().map_err(io::Error::other);
    let staged_archive = baseline.pak_data_controlled(PakLimits::default(), &mut check)?;
    let captured_archive =
        bsp::PakArchive::parse_controlled(captured_pak, PakLimits::default(), &mut check)?;
    let hdr = receipt.channel == CaptureChannel::Hdr;
    let private_samples = if hdr {
        &private_manifest.hdr_samples
    } else {
        &private_manifest.samples
    };
    let samples: BTreeSet<_> = private_samples
        .iter()
        .map(|sample| sample.texture.as_str())
        .collect();
    let staged_entries: BTreeMap<_, _> = staged_archive
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.data.as_slice()))
        .collect();
    let captured_entries: BTreeMap<_, _> = captured_archive
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.data.as_slice()))
        .collect();
    for (&name, &data) in &staged_entries {
        if !samples.contains(name) && captured_entries.get(name).copied() != Some(data) {
            return Err(invalid(format!(
                "Native capture changed or removed unrelated packed asset: {name}"
            )));
        }
    }
    let default_path = format!(
        "materials/maps/{}/cubemapdefault{}",
        private_manifest.namespace,
        receipt.channel.texture_suffix()
    );
    let ldr_default_path = format!(
        "materials/maps/{}/cubemapdefault.vtf",
        private_manifest.namespace
    );
    for name in captured_entries.keys() {
        if !staged_entries.contains_key(name)
            && *name != default_path
            && !(hdr && *name == ldr_default_path)
        {
            return Err(invalid(format!(
                "Native capture added an unregistered packed asset: {name}"
            )));
        }
    }
    let verified_samples = if hdr {
        &mut verified.hdr_samples
    } else {
        &mut verified.samples
    };
    if verified_samples.len() != private_samples.len() {
        return Err(invalid(
            "Reflection private and output sample identities differ",
        ));
    }
    for (sample, private_sample) in verified_samples.iter_mut().zip(private_samples) {
        control.checkpoint().map_err(io::Error::other)?;
        let data = captured_entries
            .get(private_sample.texture.as_str())
            .ok_or_else(|| {
                invalid(format!(
                    "Native capture omitted required reflection sample: {}",
                    private_sample.texture
                ))
            })?;
        if hash(data) == sample.bootstrap_sha256 {
            return Err(invalid(format!(
                "Native capture left an unchanged bootstrap: {}",
                sample.texture
            )));
        }
        let data = if hdr {
            super::hdr::canonicalize(data, sample.edge)?
        } else {
            data.to_vec()
        };
        if hdr {
            super::hdr::validate_sample(&data, sample, CubemapAssetPhase::Verified)?;
        } else {
            validate_sample(&data, sample, CubemapAssetPhase::Verified)?;
        }
        sample.sha256 = hash(&data);
        archive
            .entries
            .iter_mut()
            .find(|entry| entry.name == sample.texture)
            .ok_or_else(|| invalid("Original compiler sample is missing"))?
            .data = data;
    }
    if let Some(&data) = captured_entries.get(default_path.as_str()) {
        ensure_default_unmounted(game, &verified.namespace).map_err(invalid)?;
        ensure_default_unmounted(game, &private_manifest.namespace).map_err(invalid)?;
        if hdr {
            super::material::ensure_hdr_default_unmounted(game, &verified.namespace)
                .map_err(invalid)?;
            super::material::ensure_hdr_default_unmounted(game, &private_manifest.namespace)
                .map_err(invalid)?;
        }
        let default = Vtf::parse(data.to_vec()).map_err(|error| invalid(error.to_string()))?;
        let edge = u16::try_from(default.width)
            .map_err(|_| invalid("Native default cubemap width overflow"))?;
        if !edge.is_power_of_two() || edge > MAX_CUBE_EDGE {
            return Err(invalid(
                "Native default cubemap exceeds the supported dimensions",
            ));
        }
        let data = if hdr {
            super::hdr::canonicalize(data, edge)?
        } else {
            validate_cube(data, edge)?;
            data.to_vec()
        };
        let name = format!(
            "materials/maps/{}/cubemapdefault{}",
            verified.namespace,
            receipt.channel.texture_suffix()
        );
        if archive
            .entries
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case(&name))
        {
            return Err(invalid(
                "Native default cubemap collides with an existing packed asset",
            ));
        }
        let asset = CubemapSourceAsset {
            path: name.clone(),
            sha256: hash(&data),
        };
        archive.entries.push(bsp::PakEntry { name, data });
        if hdr {
            verified.hdr_default_texture = Some(asset);
        } else {
            verified.default_texture = Some(asset);
        }
    }
    if hdr && let Some(&data) = captured_entries.get(ldr_default_path.as_str()) {
        let vtf = Vtf::parse(data.to_vec()).map_err(|error| invalid(error.to_string()))?;
        let edge = u16::try_from(vtf.width)
            .map_err(|_| invalid("Native side-effect default cubemap edge overflow"))?;
        validate_cube(data, edge)?;
        if verified.default_texture.is_none() {
            return Err(invalid(
                "HDR capture emitted an LDR default without the required LDR capture default",
            ));
        }
        return Ok(Some(CubemapSourceAsset {
            path: ldr_default_path,
            sha256: hash(data),
        }));
    }
    Ok(None)
}

pub fn verify_sources(
    manifest: &CubemapAssetManifest,
    game: &GameFs,
    control: &Control,
) -> io::Result<()> {
    for source in &manifest.sources {
        control.checkpoint().map_err(io::Error::other)?;
        let bytes = game
            .read_limited(&source.path, MAX_GENERATED_BYTES)?
            .ok_or_else(|| {
                invalid(format!(
                    "Reflection source disappeared before publication: {}",
                    source.path
                ))
            })?;
        if hash(&bytes) != source.sha256 {
            return Err(invalid(format!(
                "Reflection source changed before publication: {}",
                source.path
            )));
        }
    }
    for path in &manifest.missing_sources {
        control.checkpoint().map_err(io::Error::other)?;
        if game.contains(path)? {
            return Err(invalid(format!(
                "Reflection model material candidate appeared before publication: {path}"
            )));
        }
    }
    Ok(())
}

fn integer(bytes: &[u8], offset: usize) -> io::Result<usize> {
    let value = i32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or_else(|| invalid("Truncated captured BSP header"))?
            .try_into()
            .unwrap(),
    );
    usize::try_from(value).map_err(|_| invalid("Negative captured BSP offset/count/size"))
}

fn lump_range(bytes: &[u8], index: usize) -> io::Result<Range<usize>> {
    let header = 8 + index * 16;
    let start = integer(bytes, header)?;
    let size = integer(bytes, header + 4)?;
    let end = start
        .checked_add(size)
        .ok_or_else(|| invalid("Captured BSP lump span overflow"))?;
    if end > bytes.len() || size != 0 && start < 8 + bsp::LUMP_COUNT * 16 + 4 {
        return Err(invalid(
            "Captured BSP lump exceeds file bounds or overlaps its header",
        ));
    }
    Ok(start..end)
}

fn verify_non_pak<'a>(
    before_bytes: &[u8],
    after_bytes: &'a [u8],
    before: &Bsp,
    control: &Control,
) -> io::Result<&'a [u8]> {
    control.checkpoint().map_err(io::Error::other)?;
    let revision = 8 + bsp::LUMP_COUNT * 16;
    if before_bytes.get(..8) != after_bytes.get(..8)
        || before_bytes.get(revision..revision + 4) != after_bytes.get(revision..revision + 4)
    {
        return Err(invalid(
            "Native capture changed non-PAK BSP metadata, geometry, lighting, entities or game records",
        ));
    }
    let mut pak = &[][..];
    let mut spans = Vec::with_capacity(bsp::LUMP_COUNT);
    for index in 0..bsp::LUMP_COUNT {
        control.checkpoint().map_err(io::Error::other)?;
        let span = lump_range(after_bytes, index)?;
        let captured = &after_bytes[span.clone()];
        if !span.is_empty() {
            spans.push(span);
        }
        let header = 8 + index * 16;
        if index == bsp::lump::PAKFILE {
            if after_bytes[header + 8..header + 16] != [0; 8] {
                return Err(invalid("Captured BSP PAK must be uncompressed version 0"));
            }
            pak = captured;
            continue;
        }
        let original = &before_bytes[lump_range(before_bytes, index)?];
        if before_bytes[header + 8..header + 16] != after_bytes[header + 8..header + 16]
            || original.len() != captured.len()
            || index != bsp::lump::GAME_LUMP && original != captured
        {
            return Err(invalid(
                "Native capture changed non-PAK BSP metadata, geometry, lighting, entities or game records",
            ));
        }
    }
    spans.sort_unstable_by_key(|span| span.start);
    if spans.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(invalid("Captured BSP lump spans overlap"));
    }
    let before_game = normalized_game_lump(before_bytes, &before.game_lumps, control)?;
    let after_game = normalized_game_lump(after_bytes, &before.game_lumps, control)?;
    if before_game != after_game {
        return Err(invalid(
            "Native capture changed game-lump bytes outside absolute entry offsets",
        ));
    }
    Ok(pak)
}

fn normalized_game_lump(
    bytes: &[u8],
    expected: &[bsp::GameLump],
    control: &Control,
) -> io::Result<Vec<u8>> {
    let span = lump_range(bytes, bsp::lump::GAME_LUMP)?;
    let (start, end) = (span.start, span.end);
    let data = &bytes[span];
    let count = integer(data, 0)?;
    let directory_end = 4usize
        .checked_add(
            count
                .checked_mul(16)
                .ok_or_else(|| invalid("Game-lump count overflow"))?,
        )
        .ok_or_else(|| invalid("Game-lump directory overflow"))?;
    if count > 4096 || directory_end > data.len() || count != expected.len() {
        return Err(invalid("Invalid game-lump entry count"));
    }
    let mut spans = Vec::with_capacity(count);
    for (index, entry) in expected.iter().enumerate() {
        control.checkpoint().map_err(io::Error::other)?;
        let field = 4 + index * 16 + 8;
        let offset = integer(data, field)?;
        let length = integer(data, field + 4)?;
        let limit = offset
            .checked_add(length)
            .ok_or_else(|| invalid("Game-lump entry span overflow"))?;
        if offset < start + directory_end || limit > end {
            return Err(invalid("Game-lump entry escapes its payload/BSP"));
        }
        if bytes[offset..limit] != entry.data {
            return Err(invalid("Native capture changed game-lump payloads"));
        }
        spans.push((offset, limit));
    }
    spans.sort_unstable();
    if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(invalid("Overlapping game-lump entry payloads"));
    }
    let mut normalized = data.to_vec();
    for index in 0..count {
        let field = 4 + index * 16 + 8;
        normalized[field..field + 4].fill(0);
    }
    Ok(normalized)
}
