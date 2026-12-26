use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildSettings {
    pub lighting: String,
    #[serde(default = "default_terrain_lighting_normals")]
    pub terrain_lighting_normals: String,
    pub physics: String,
    #[serde(default = "default_postprocess_order")]
    pub postprocess_order: String,
    pub sky_quality: String,
    pub visibility: String,
    pub bounces: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub styled_model_bounces: bool,
    pub smoothing_angle: u8,
    #[serde(
        default = "default_lighting_work_limit",
        skip_serializing_if = "is_default_lighting_work_limit"
    )]
    pub lighting_work_limit: u64,
    #[serde(default)]
    pub generate_reflections: bool,
    #[serde(default = "default_reflection_bounces")]
    #[schemars(range(min = 1, max = compiler::MAX_REFLECTION_BOUNCES))]
    pub reflection_bounces: u8,
    #[serde(
        default = "default_radar_overview",
        skip_serializing_if = "is_radar_off"
    )]
    pub radar_overview: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pack_sky_assets: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pack_water_assets: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pack_static_prop_assets: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bake_static_prop_vertices: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reflect_static_props: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub brush_texture_shadows: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub colored_texture_shadows: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refine_ambient_probes: bool,
}

fn default_terrain_lighting_normals() -> String {
    compiler::TerrainLightingNormals::Authored.name().into()
}

fn default_reflection_bounces() -> u8 {
    compiler::Options::default().reflection_bounces
}

fn default_radar_overview() -> String {
    compiler::radar::Mode::default().setting()
}

fn is_radar_off(value: &str) -> bool {
    value == "off"
}

fn default_postprocess_order() -> String {
    compiler::PostprocessOrder::LightingThenPhysics
        .name()
        .into()
}

fn default_lighting_work_limit() -> u64 {
    compiler::DEFAULT_LIGHTING_WORK_LIMIT
}

fn is_default_lighting_work_limit(value: &u64) -> bool {
    *value == compiler::DEFAULT_LIGHTING_WORK_LIMIT
}

impl From<compiler::Options> for BuildSettings {
    fn from(options: compiler::Options) -> Self {
        Self::from_options(options)
    }
}

impl BuildSettings {
    pub fn from_options(options: compiler::Options) -> Self {
        Self {
            lighting: options.lighting.name().into(),
            terrain_lighting_normals: options.terrain_lighting_normals.name().into(),
            physics: options.physics.name().into(),
            postprocess_order: options.postprocess_order.name().into(),
            sky_quality: options.sky_quality.name().into(),
            visibility: options.visibility.name().into(),
            bounces: options.bounces,
            styled_model_bounces: options.styled_model_bounces,
            smoothing_angle: options.smoothing_angle,
            lighting_work_limit: options.lighting_work_limit,
            generate_reflections: options.generate_reflections,
            reflection_bounces: options.reflection_bounces,
            radar_overview: options.radar_overview.setting(),
            pack_sky_assets: options.pack_sky_assets,
            pack_water_assets: options.pack_water_assets,
            pack_static_prop_assets: options.pack_static_prop_assets,
            bake_static_prop_vertices: options.bake_static_prop_vertices,
            reflect_static_props: options.reflect_static_props,
            brush_texture_shadows: options.brush_texture_shadows,
            colored_texture_shadows: options.colored_texture_shadows,
            refine_ambient_probes: options.refine_ambient_probes,
        }
    }

    pub fn options(&self) -> Result<compiler::Options, String> {
        compiler::Options {
            lighting: compiler::LightingMode::parse(&self.lighting)?,
            terrain_lighting_normals: compiler::TerrainLightingNormals::parse(
                &self.terrain_lighting_normals,
            )?,
            physics: compiler::PhysicsMode::parse(&self.physics)?,
            postprocess_order: compiler::PostprocessOrder::parse(&self.postprocess_order)?,
            sky_quality: compiler::SkyQuality::parse(&self.sky_quality)?,
            visibility: compiler::VisibilityMode::parse(&self.visibility)?,
            bounces: self.bounces,
            styled_model_bounces: self.styled_model_bounces,
            smoothing_angle: self.smoothing_angle,
            lighting_work_limit: self.lighting_work_limit,
            generate_reflections: self.generate_reflections,
            reflection_bounces: self.reflection_bounces,
            radar_overview: compiler::radar::Mode::parse(&self.radar_overview)?,
            pack_sky_assets: self.pack_sky_assets,
            pack_water_assets: self.pack_water_assets,
            pack_static_prop_assets: self.pack_static_prop_assets,
            bake_static_prop_vertices: self.bake_static_prop_vertices,
            reflect_static_props: self.reflect_static_props,
            brush_texture_shadows: self.brush_texture_shadows,
            colored_texture_shadows: self.colored_texture_shadows,
            refine_ambient_probes: self.refine_ambient_probes,
        }
        .validate()
    }
}

impl BuildSettings {
    pub(crate) fn report(&self) -> serde_json::Value {
        let mut settings = serde_json::json!(self);
        settings["lighting_work_limit"] = self.lighting_work_limit.into();
        settings["styled_model_bounces"] = self.styled_model_bounces.into();
        settings["brush_texture_shadows"] = self.brush_texture_shadows.into();
        settings["colored_texture_shadows"] = self.colored_texture_shadows.into();
        settings["reflect_static_props"] = self.reflect_static_props.into();
        settings["refine_ambient_probes"] = self.refine_ambient_probes.into();
        settings["radar_overview"] = self.radar_overview.as_str().into();
        settings
    }

    pub fn description(&self) -> Result<String, String> {
        let options = self.options()?;
        let enabled = [
            (
                options.styled_model_bounces,
                "switchable light bounced onto models",
            ),
            (options.refine_ambient_probes, "ambient probe refinement"),
            (options.brush_texture_shadows, "brush texture shadows"),
            (options.colored_texture_shadows, "colored texture shadows"),
            (
                options.bake_static_prop_vertices,
                "static-prop vertex lighting",
            ),
            (options.reflect_static_props, "reflected static-prop light"),
            (options.radar_overview.enabled(), "radar overview"),
            (options.pack_sky_assets, "sky packing"),
            (options.pack_water_assets, "liquid packing"),
            (options.pack_static_prop_assets, "static-prop packing"),
        ]
        .into_iter()
        .filter_map(|(enabled, label)| enabled.then_some(label))
        .collect::<Vec<_>>();
        let mut description = format!(
            "{} · {} · {} · {} · {} · {} · {} · {}° brush smoothing",
            options.lighting.label(),
            options.terrain_lighting_normals.label(),
            options.physics.label(),
            options.postprocess_order.label(),
            options.visibility.label(),
            options.sky_quality.label(),
            compiler::bounce_label(options.bounces),
            options.smoothing_angle,
        );
        if options.lighting_work_limit != compiler::DEFAULT_LIGHTING_WORK_LIMIT {
            description.push_str(&format!(
                " · {} lighting work units",
                options.lighting_work_limit
            ));
        }
        if options.generate_reflections {
            description.push_str(" · ");
            description.push_str(&crate::count::count(
                options.reflection_bounces.into(),
                "reflection bounce",
                "reflection bounces",
            ));
        }
        if !enabled.is_empty() {
            description.push_str(" · ");
            description.push_str(&enabled.join(", "));
        }
        Ok(description)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.options().map(|_| ())
    }

    pub(crate) fn update(&self) -> crate::session::compilation::BuildSettingsUpdate<'_> {
        crate::session::compilation::BuildSettingsUpdate {
            lighting: Some(&self.lighting),
            terrain_lighting_normals: Some(&self.terrain_lighting_normals),
            physics: Some(&self.physics),
            postprocess_order: Some(&self.postprocess_order),
            sky_quality: Some(&self.sky_quality),
            visibility: Some(&self.visibility),
            bounces: Some(self.bounces),
            styled_model_bounces: Some(self.styled_model_bounces),
            smoothing_angle: Some(self.smoothing_angle),
            lighting_work_limit: Some(self.lighting_work_limit),
            generate_reflections: Some(self.generate_reflections),
            reflection_bounces: Some(self.reflection_bounces),
            radar_overview: Some(&self.radar_overview),
            pack_sky_assets: Some(self.pack_sky_assets),
            pack_water_assets: Some(self.pack_water_assets),
            pack_static_prop_assets: Some(self.pack_static_prop_assets),
            bake_static_prop_vertices: Some(self.bake_static_prop_vertices),
            reflect_static_props: Some(self.reflect_static_props),
            brush_texture_shadows: Some(self.brush_texture_shadows),
            colored_texture_shadows: Some(self.colored_texture_shadows),
            refine_ambient_probes: Some(self.refine_ambient_probes),
        }
    }
}
