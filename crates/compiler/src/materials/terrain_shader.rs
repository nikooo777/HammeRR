use source_formats::bsp::surf;
use source_formats::keyvalues::Node;
use source_formats::vmt::{self, Material};
use source_formats::vtf::Vtf;

use super::Materials;
use super::flat_terrain::{
    capture_texture, checked_path, checked_reference, texture_provider, validate_texture,
};
use crate::Control;
use crate::brush_shadow_casters::static_material_raw;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Inputs {
    Unbumped,
    NormalMapped,
    InvalidBase(String),
}

impl Inputs {
    pub(super) fn from_material(material: &Material) -> Self {
        if material.params.iter().any(|(key, _)| normal_parameter(key))
            || material.blocks.iter().any(normal_block)
        {
            Self::NormalMapped
        } else {
            Self::Unbumped
        }
    }

    pub(super) fn check_base(&mut self, texture: &Vtf) {
        if matches!(self, Self::NormalMapped)
            && let Err(error) = validate_texture(texture, false)
        {
            *self = Self::InvalidBase(error);
        }
    }
}

fn normal_parameter(key: &str) -> bool {
    let key = key.rsplit('?').next().unwrap_or(key);
    key.starts_with("$bumpmap") || key.starts_with("$normalmap")
}

fn normal_block(node: &Node) -> bool {
    normal_parameter(&node.key.to_ascii_lowercase())
        || node
            .children()
            .is_some_and(|nodes| nodes.iter().any(normal_block))
}

impl Materials<'_> {
    pub(crate) fn native_terrain_shader(
        &mut self,
        index: usize,
        control: &Control,
    ) -> Result<(), String> {
        control.checkpoint()?;
        let info = self.get(index);
        let path = vmt::material_path(&info.name);
        if !info.found {
            return Err(format!(
                "Native client terrain material {path} was not found"
            ));
        }
        if !info.lit() {
            return Err(format!(
                "Native client terrain normals require a lit material: {path}"
            ));
        }
        if info.terrain_shader == Inputs::Unbumped {
            if info.surface & surf::BUMPLIGHT != 0 {
                return Err(format!(
                    "{path}: SURF_BUMPLIGHT requires a terrain normal map"
                ));
            }
            return Ok(());
        }
        checked_path(&path)?;
        checked_reference(&info.name.replace('\\', "/").to_ascii_lowercase(), ".vmt")?;
        let source = self
            .compile_reads
            .retained(&path)
            .map_err(|error| error.to_string())?;
        let direct = static_material_raw(&path, source.bytes(), &["lightmappedgeneric", "worldvertextransition"])
            .map_err(|error| format!("Native client normal maps require a plain LightmappedGeneric or WorldVertexTransition material: {error}"))?;
        if !direct {
            return Err(format!(
                "Native client terrain normal maps do not support Patch material {path}"
            ));
        }
        let text = std::str::from_utf8(source.bytes()).map_err(|error| error.to_string())?;
        let material = Material::parse(text).map_err(|error| format!("{path}: {error}"))?;
        let transition = material.shader == "worldvertextransition";
        for (key, value) in &material.params {
            let supported = match key.as_str() {
                "$basetexture"
                | "$albedo"
                | "$bumpmap"
                | "$nodiffusebumplighting"
                | "$surfaceprop"
                | "$surfaceprop2"
                | "$reflectivity"
                | "%detailtype"
                | "%keywords" => true,
                "$basetexture2" | "$bumpmap2" => transition,
                "$ssbump" => value.trim() == "0",
                _ => false,
            };
            if !supported {
                return Err(format!(
                    "Native client terrain normal maps do not support {key} in {path}"
                ));
            }
        }
        if material.get("$bumpmap").is_none() {
            return Err(format!(
                "{path}: native terrain normal mapping requires a primary $bumpmap"
            ));
        }
        let diffuse_bump = material.get("$nodiffusebumplighting").map(str::trim) != Some("1");
        if diffuse_bump != (info.surface & surf::BUMPLIGHT != 0) {
            return Err(format!(
                "{path}: native terrain diffuse bump selection disagrees with SURF_BUMPLIGHT"
            ));
        }
        let base = material.primary_base_texture_key()?.ok_or_else(|| {
            format!("{path}: native terrain normal mapping requires $basetexture")
        })?;
        texture_provider(&material, base, &path)?;
        info.texture_metrics()?;
        if let Inputs::InvalidBase(error) = &info.terrain_shader {
            return Err(format!("{path} {base}: {error}"));
        }
        capture_texture(self, &material, "$bumpmap", &path, control)?;
        if transition {
            capture_texture(self, &material, "$basetexture2", &path, control)?;
            if material.get("$bumpmap2").is_some() {
                capture_texture(self, &material, "$bumpmap2", &path, control)?;
            }
        }
        Ok(())
    }
}
