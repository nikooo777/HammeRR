use std::collections::{BTreeMap, BTreeSet};

use compiler::asset_sources::{AssetSourceGuard, BuildMaterialSources};
use render::{
    MaterialId,
    models::{Asset, Instance},
};
use source_formats::{
    gamefs::GameFs,
    vmt::{Material, material_path, texture_path},
    vtf::Vtf,
};

use super::*;

pub(super) const MAX_ASSET_BYTES: usize = 64 * 1024 * 1024;
const MAX_ASSET_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MATERIAL_BYTES: usize = 1024 * 1024;
const MAX_MATERIALS: usize = 128;
const MAX_MODEL_ASSETS: usize = 64;
const MAX_PATH_BYTES: usize = 1024;
const MAX_MOUNTS: usize = 128;

pub(super) struct PreparedAssets {
    pub mesh: SceneMesh,
    pub guard: AssetSourceGuard,
    pub bytes: usize,
    pub native_modulation: Result<(), String>,
}

#[derive(Clone, Copy)]
enum Receiver {
    Card,
    Model,
}

fn observe(
    sources: &BuildMaterialSources,
    game: &GameFs,
    path: &str,
    maximum: usize,
    control: &Control,
) -> std::io::Result<Option<Vec<u8>>> {
    control.checkpoint().map_err(std::io::Error::other)?;
    if path.len() > MAX_PATH_BYTES {
        return Err(std::io::Error::other(
            "Compiled detail preview paths exceed 1024 bytes",
        ));
    }
    let asset = sources.read_asset(game, path, maximum)?;
    Ok(asset.map(|asset| asset.bytes().to_vec()))
}

impl Receiver {
    fn native_material(self, name: &str, material: &Material) -> Result<(), String> {
        if matches!(self, Self::Card) {
            compiler::detail_sprite_atlas_texture(material)
                .map_err(|error| format!("Detail material {name}: {error}"))?;
        }
        let (enabled, disabled, contract): (&[&str], &[&str], &str) = match self {
            Self::Card => (
                &["$vertexcolor", "$vertexalpha", "$translucent", "$nocull"],
                &[],
                "a translucent vertex-color and vertex-alpha UnlitGeneric card atlas",
            ),
            Self::Model => (
                &["$model"],
                &["$vertexcolor", "$vertexalpha"],
                "a plain opaque, alpha-tested or translucent UnlitGeneric model material",
            ),
        };
        let supported_blend = match self {
            Self::Card => true,
            Self::Model => matches!(
                (material.get("$alphatest"), material.get("$translucent")),
                (None | Some("0"), None | Some("0" | "1")) | (Some("1"), None | Some("0"))
            ),
        };
        if supported_blend
            && enabled.iter().all(|key| material.get(key) == Some("1"))
            && disabled
                .iter()
                .all(|key| matches!(material.get(key), None | Some("0")))
            && matches!(material.get("$nocull"), None | Some("0" | "1"))
        {
            return Ok(());
        }
        Err(format!(
            "Native detail modulation requires {contract}: {name}"
        ))
    }
}

fn detail_base_texture(name: &str, material: &Material) -> Result<String, String> {
    let texture = material
        .get("$basetexture")
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("Detail material {name} has no base texture"))?;
    if texture.len() > MAX_PATH_BYTES {
        return Err("Compiled detail texture paths exceed 1024 bytes".into());
    }
    Ok(texture_path(texture))
}

fn static_detail_texture(texture: &Vtf) -> bool {
    texture.frames == 1
        && texture.faces == 1
        && texture.depth == 1
        && texture.width <= 4096
        && texture.height <= 4096
}

impl Session {
    fn read_detail_material(
        &self,
        name: &str,
        sources: &BuildMaterialSources,
        control: &Control,
    ) -> Result<Material, String> {
        if name.len() > MAX_PATH_BYTES {
            return Err("Compiled detail material paths exceed 1024 bytes".into());
        }
        let material = Material::load_with_reader(&material_path(name), &mut |path| {
            observe(sources, &self.game, path, MAX_MATERIAL_BYTES, control)
        })
        .map_err(|error| format!("Detail material {name}: {error}"))?
        .ok_or_else(|| format!("Detail material {name} is missing"))?;
        if material.shader != "unlitgeneric"
            || !material.blocks.is_empty()
            || material.params.iter().any(|(key, _)| {
                ![
                    "$basetexture",
                    "$model",
                    "$surfaceprop",
                    "$translucent",
                    "$alphatest",
                    "$nocull",
                    "$vertexcolor",
                    "$vertexalpha",
                ]
                .contains(&key.as_str())
            })
        {
            return Err(format!(
                "Detail material {name} needs a static UnlitGeneric base texture; effects, overrides and other parameters are unsupported by this preview"
            ));
        }
        Ok(material)
    }

    pub(super) fn validate_native_card_atlas(
        &self,
        name: &str,
        control: &Control,
    ) -> Result<(), String> {
        if self.game.mounts.len() > MAX_MOUNTS {
            return Err("Compiled detail previews support at most 128 mounted search paths".into());
        }
        let sources = BuildMaterialSources::bounded(MAX_ASSET_BYTES, 512, 4096, 8192);
        let material = self.read_detail_material(name, &sources, control)?;
        Receiver::Card.native_material(name, &material)?;
        let texture = detail_base_texture(name, &material)?;
        let bytes = observe(
            &sources,
            &self.game,
            &texture,
            MAX_ASSET_FILE_BYTES,
            control,
        )
        .map_err(|error| format!("Detail texture {texture}: {error}"))?
        .ok_or_else(|| format!("Detail texture {texture} is missing"))?;
        let texture =
            Vtf::parse(bytes).map_err(|error| format!("Detail texture {texture}: {error}"))?;
        compiler::validate_detail_sprite_atlas_texture(&texture)
            .map_err(|error| format!("Detail material {name}: {error}"))?;
        control.checkpoint()
    }

    fn prepare_detail_material(
        &mut self,
        name: &str,
        sources: &BuildMaterialSources,
        control: &Control,
        receiver: Receiver,
    ) -> Result<(MaterialId, Result<(), String>), String> {
        let material = self.read_detail_material(name, sources, control)?;
        let native_modulation = receiver.native_material(name, &material);
        let texture = detail_base_texture(name, &material)?;
        observe(sources, &self.game, &texture, MAX_ASSET_FILE_BYTES, control)
            .map_err(|error| format!("Detail texture {texture}: {error}"))?
            .ok_or_else(|| format!("Detail texture {texture} is missing"))?;
        let id = self.materials.reload_limited(
            &self.game,
            name,
            [MAX_MATERIAL_BYTES, MAX_ASSET_FILE_BYTES],
        )?;
        let info = self.materials.get(id);
        if info.error.is_some()
            || info.missing
            || !info.matches_material(&material)
            || info.display_texture.as_deref() != Some(texture.as_str())
            || info
                .base
                .as_ref()
                .is_none_or(|texture| !static_detail_texture(texture))
        {
            return Err(format!(
                "Detail material {name} has an unavailable or unsupported static 2D display texture"
            ));
        }
        control.checkpoint()?;
        let native_modulation = native_modulation.and_then(|()| match receiver {
            Receiver::Card => compiler::validate_detail_sprite_atlas_texture(
                info.base
                    .as_ref()
                    .ok_or("Detail atlas texture is unavailable")?,
            )
            .map_err(|error| format!("Detail material {name}: {error}")),
            Receiver::Model => Ok(()),
        });
        Ok((id, native_modulation))
    }

    pub(super) fn prepare_detail_assets(
        &mut self,
        records: &DetailProps,
        atlas: &str,
        control: &Control,
    ) -> Result<PreparedAssets, String> {
        if self.game.mounts.len() > MAX_MOUNTS {
            return Err("Compiled detail previews support at most 128 mounted search paths".into());
        }
        let sources = BuildMaterialSources::bounded(MAX_ASSET_BYTES, 512, 4096, 8192);
        let mut materials = BTreeMap::new();
        let mut native_modulation = Ok(());
        let mut assets = BTreeMap::<String, Arc<Asset>>::new();
        let mut instances = Vec::new();
        instances
            .try_reserve_exact(records.props.len())
            .map_err(|_| "Detail instance allocation failed")?;
        let mut parts = Vec::new();
        parts
            .try_reserve_exact(records.props.len())
            .map_err(|_| "Compiled detail spatial allocation failed")?;
        let mut vertices = 0usize;
        let mut indices = 0usize;
        let mut facing_models = false;
        let mut asset_bytes = 0usize;
        let mut texture_bytes = 0usize;
        let mut textures = BTreeSet::new();
        let empty = render::compiled_details::model_scene(&self.game, &mut self.materials, &[]);
        for (ordinal, prop) in records
            .props
            .iter()
            .enumerate()
            .filter(|(_, prop)| prop.kind == 0)
        {
            control.checkpoint()?;
            let name = records
                .model_name(usize::from(prop.model))
                .map_err(|error| error.to_string())?;
            if !assets.contains_key(name) {
                if assets.len() >= MAX_MODEL_ASSETS {
                    return Err("Compiled details exceed 64 unique model assets".into());
                }
                let stem = name
                    .strip_suffix(".mdl")
                    .ok_or("Compiled detail model must end in .mdl")?;
                let paths = [
                    name.to_owned(),
                    format!("{stem}.vvd"),
                    format!("{stem}.dx90.vtx"),
                ];
                let mut inputs = Vec::with_capacity(paths.len());
                for path in paths {
                    inputs.push(
                        observe(&sources, &self.game, &path, MAX_ASSET_FILE_BYTES, control)
                            .map_err(|error| format!("Detail model {name}: {error}"))?
                            .ok_or_else(|| format!("Detail model asset {path} is missing"))?,
                    );
                }
                let identity = render::models::source_identity(&inputs[0], &inputs[1], &inputs[2]);
                let asset = self
                    .models
                    .borrow_mut()
                    .get_verified(&self.game, name, identity)
                    .map_err(|error| format!("Detail model {name}: {error}"))?;
                drop(inputs);
                asset_bytes = asset_bytes
                    .checked_add(asset.geometry_bytes())
                    .ok_or("Detail model asset size overflow")?;
                if asset_bytes > MAX_ASSET_BYTES {
                    return Err("Compiled detail model assets exceed 64 MiB".into());
                }
                let bindings = asset.materials()?;
                let skin = asset
                    .model
                    .skins
                    .first()
                    .ok_or_else(|| format!("Detail model {name} has no skin 0"))?;
                for part in asset.model.parts_for_body(0) {
                    let material = skin
                        .get(part.material)
                        .ok_or("Detail model skin material is invalid")?;
                    let name = bindings
                        .get(*material)
                        .ok_or("Detail model material binding is invalid")?;
                    if !materials.contains_key(name) {
                        if materials.len() >= MAX_MATERIALS {
                            return Err("Compiled details exceed 128 materials".into());
                        }
                        let (id, support) =
                            self.prepare_detail_material(name, &sources, control, Receiver::Model)?;
                        native_modulation = native_modulation.and(support);
                        charge_texture(self.materials.get(id), &mut textures, &mut texture_bytes)?;
                        materials.insert(name.clone(), id);
                    }
                }
                drop(bindings);
                assets.insert(name.to_owned(), asset);
            }
            let asset = &assets[name];
            let facing = prop.orientation != 0;
            let (origin, angles) = if facing {
                ([0.0; 3], [0.0; 3])
            } else {
                (prop.origin, prop.angles)
            };
            let instance = Instance::compiled_detail(asset.clone(), origin, angles)
                .map_err(|error| format!("Detail record {ordinal}, {name}: {error}"))?;
            if !instance.has_geometry() {
                return Err(format!(
                    "Detail record {ordinal}, {name} has no body-0 geometry"
                ));
            }
            let first_vertex = vertices;
            let first_wire = indices * 2;
            let bounds = if facing {
                facing_models = true;
                prop.camera_facing_model_bounds(
                    asset.model.header,
                    asset.model.bounds,
                    map_core::checks::SOURCE_COORDINATE_LIMIT,
                )
                .map_err(|error| format!("Detail record {ordinal}, {name}: {error}"))?
            } else {
                let (low, high) = instance.bounds();
                [low, high]
            };
            vertices = vertices
                .checked_add(instance.asset.model.vertices.len())
                .ok_or("Detail vertex count overflow")?;
            indices = indices
                .checked_add(
                    instance
                        .asset
                        .model
                        .parts_for_body(0)
                        .map(|part| part.indices.len())
                        .sum::<usize>(),
                )
                .ok_or("Detail index count overflow")?;
            empty.check_compiled_detail_capacity(vertices, indices)?;
            parts.push(render::compiled_details::Part {
                ordinal,
                vertices: first_vertex..vertices,
                wires: first_wire..indices * 2,
                billboards: 0..0,
                bounds,
            });
            instances.push(instance);
        }
        let card_atlas = if records.props.iter().any(|prop| prop.kind != 0) {
            if !materials.contains_key(atlas) && materials.len() >= MAX_MATERIALS {
                return Err("Compiled details exceed 128 materials".into());
            }
            let (id, support) =
                self.prepare_detail_material(atlas, &sources, control, Receiver::Card)?;
            native_modulation = native_modulation.and(support);
            let info = self.materials.get(id);
            charge_texture(info, &mut textures, &mut texture_bytes)?;
            let base = info
                .base
                .as_ref()
                .ok_or("Detail atlas texture is unavailable")?;
            Some((id, [base.width, base.height]))
        } else {
            None
        };
        let mut mesh =
            render::compiled_details::model_scene(&self.game, &mut self.materials, &instances);
        mesh.check_compiled_detail_capacity(0, 0)?;
        if mesh.vertices.len() != vertices
            || mesh.indices.len() != indices
            || mesh.wire_lines.len() != indices * 2
        {
            return Err("Compiled detail model rendering ranges changed during preparation".into());
        }
        if facing_models {
            mesh.mins = glam::Vec3::splat(f32::INFINITY);
            mesh.maxs = glam::Vec3::splat(f32::NEG_INFINITY);
            for part in &parts {
                control.checkpoint()?;
                let prop = &records.props[part.ordinal];
                if prop.orientation != 0 {
                    mesh.set_compiled_detail_model_facing(prop, part.vertices.clone())
                        .map_err(|error| format!("Detail record {}: {error}", part.ordinal))?;
                }
                mesh.mins = mesh.mins.min(part.bounds[0].as_vec3());
                mesh.maxs = mesh.maxs.max(part.bounds[1].as_vec3());
            }
        }
        mesh.detail_parts = parts;
        for (ordinal, prop) in records
            .props
            .iter()
            .enumerate()
            .filter(|(_, prop)| prop.kind != 0)
        {
            control.checkpoint()?;
            let first_vertex = mesh.vertices.len();
            let first_wire = mesh.wire_lines.len();
            let first_billboard = mesh.detail_billboards.len();
            let (material, size) = card_atlas.ok_or("Detail card requires a prepared atlas")?;
            let sprite = records.sprites[usize::from(prop.model)]
                .for_atlas(size)
                .map_err(|error| format!("Detail record {ordinal}: {error}"))?;
            mesh.add_compiled_detail_card(material, ordinal, prop, sprite)
                .map_err(|error| format!("Detail record {ordinal}: {error}"))?;
            let bounds = if mesh.detail_billboards.len() != first_billboard {
                mesh.detail_billboards[first_billboard].bounds()
            } else {
                mesh.vertices[first_vertex..]
                    .iter()
                    .map(|vertex| glam::DVec3::from_array(vertex.position.map(f64::from)))
                    .fold(
                        [
                            glam::DVec3::splat(f64::INFINITY),
                            glam::DVec3::splat(f64::NEG_INFINITY),
                        ],
                        |[low, high], point| [low.min(point), high.max(point)],
                    )
            };
            mesh.detail_parts.push(render::compiled_details::Part {
                ordinal,
                vertices: first_vertex..mesh.vertices.len(),
                wires: first_wire..mesh.wire_lines.len(),
                billboards: first_billboard..mesh.detail_billboards.len(),
                bounds,
            });
        }
        if mesh.compiled_detail_bytes() > render::compiled_details::MAX_BYTES {
            return Err("Compiled detail retained geometry exceeds 32 MiB".into());
        }
        let guard = sources
            .original_source_guard(control, MAX_METADATA_BYTES)
            .map_err(|error| error.to_string())?;
        control.checkpoint()?;
        Ok(PreparedAssets {
            mesh,
            guard,
            bytes: asset_bytes + texture_bytes,
            native_modulation,
        })
    }
}

fn charge_texture(
    info: &render::materials::MaterialInfo,
    textures: &mut BTreeSet<String>,
    bytes: &mut usize,
) -> Result<(), String> {
    let name = info
        .display_texture
        .as_ref()
        .ok_or("Detail material has no display texture identity")?;
    if textures.insert(name.clone()) {
        let texture = info
            .base
            .as_ref()
            .ok_or("Detail material has no display texture")?;
        let decoded = (texture.width as usize)
            .checked_mul(texture.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or("Detail texture size overflow")?;
        *bytes = bytes
            .checked_add(
                decoded
                    .checked_mul(2)
                    .ok_or("Detail texture mip size overflow")?,
            )
            .ok_or("Detail texture total overflow")?;
        if *bytes > MAX_ASSET_BYTES {
            return Err("Compiled detail texture payloads exceed 64 MiB".into());
        }
    }
    Ok(())
}
