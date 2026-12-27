use serde::Serialize;

mod transport;
pub(crate) use transport::Transport;

pub const MAX_LIGHTS: usize = 32;
pub const MAX_SUNS: usize = 1;
pub const MAX_SHADOW_TRIANGLES: usize = 262_144;
pub const MAX_INDIRECT_SAMPLES: usize = 524_288;
pub const POINT_KIND: f32 = 0.0;
pub const SPOT_KIND: f32 = 1.0;
pub const SUN_KIND: f32 = 2.0;
pub const MAX_DIAGNOSTICS: usize = 128;
#[derive(Serialize)]
pub struct Limits {
    pub lights: usize,
    pub suns: usize,
    pub shadow_triangles: usize,
    pub indirect_samples: usize,
    pub diagnostics: usize,
    pub exposure_ev: [i32; 2],
    pub receiver_counts: &'static str,
    pub policy: &'static str,
}

pub fn limits() -> Limits {
    Limits {
        lights: MAX_LIGHTS,
        suns: MAX_SUNS,
        shadow_triangles: MAX_SHADOW_TRIANGLES,
        indirect_samples: MAX_INDIRECT_SAMPLES,
        diagnostics: MAX_DIAGNOSTICS,
        exposure_ev: [-8, 8],
        receiver_counts: RECEIVER_COUNTS,
        policy: POLICY,
    }
}

pub const RECEIVER_COUNTS: &str = "flat brush polygons counted separately from admitted/excluded terrain surfaces and drawn triangles; outline-only terrain has zero drawn triangles; separate authored model instance/part/drawn-triangle counts; resource guides and helpers excluded by category";

pub const POLICY: &str = "Authored LDR or HDR point/spot and direct-sun preview; the explicit lighting channel is independent of skybox channel/exposure and defaults to LDR. At most 32 lights including one light_environment. Named and unnamed point and spot lights use map-start switch state and compiler style patterns at 10 Hz on the shared material clock (default 0 s). No game I/O. Optional sky ambient defaults off and uses the selected channel's compiler ambient or half-sun default. HDR uses compiler HDR overrides, gains and absent/negative-RGB inheritance; malformed requested HDR excludes the source without LDR substitution. Direct and ambient share the same slot and per-channel radiance budget. Fast interpolates unshadowed vertex lighting with constant sky ambient. Detail traces hard direct shadows against visible opaque world, detail, brush, terrain and authored model triangles, including solid nodraw and light blockers. Direct sun and sky ambient require a first sky-face hit. Open void is dark. Detail estimates sky ambient and one diffuse bounce from direct-lit receiver fronts using 16 cosine-weighted rays per 32-unit brush grid sample or terrain/model vertex. Bounce uses $reflectivity or base VTF reflectivity, with triangle-average terrain blend. Shadow flags on entities, cutout/translucent shadows, penumbrae, baked lighting and native tone mapping are outside this preview. Sun uses direction without point attenuation; spread does not add illumination. Malformed requested ambient excludes the entire sun; disabled ambient ignores its fields. Every conflicting visible sun is excluded. Sun sources follow the same current-render-document and visible-working-region filtering as point/spot lights, unlike compiler cordons; sky-camera miniatures retain separate fixed shading. Opaque flat LightmappedGeneric brush polygons and world/func_detail terrain with checked sewn LOD normals; terrain admits single-base materials and WorldVertexTransition with both exact declared static 2D ordinary LDR repeat-sampled color textures. Unbumped WorldVertexTransition supports Fast and Detail. Bumped WorldVertexTransition requires Normal maps, Detail, and checked normal assets and tangent frames for the whole receiver. Two-base terrain excludes display overrides, nonidentity transforms, proxies/fallbacks, alpha/translucency, detail, blend modulation and other shader effects. Authored selected MDL meshes require whole-instance opaque single-base VertexLitGeneric admission, Normal render mode and checked transformed normals. Bumped model materials require Normal maps, Detail, verified stored tangent frames and an admitted map. Plain opaque VertexLitGeneric Phong also requires an explicit $phong 1, fixed $phongexponent 1/1024–1024, $phongboost 0–64 and nondecreasing $phongfresnelranges [min middle max] in 0–1. It uses bump alpha for the view-dependent direct lobe. Ambient stays diffuse. Alternate masks, exponent textures, envmaps, other material effects and nonidentity base or bump transforms are outside this profile. Admitted base-alpha self-illumination blends lit color with the tinted base texture before exposure. Plain UnlitGeneric keeps its full texture color. An admitted named LDR environment cube adds view-dependent reflection before display exposure. Visible material glow affects only its own surface. Proxies and other unsupported material declarations are excluded. Excluded surfaces retain their ordinary display. Fast can miss small pools on large faces. Detail evaluates direct lighting per fragment and composes with supported normal maps. Linear base × tint × diffuse contribution plus any admitted specular, normalized by 255, exposure 2^EV, per-channel Reinhard, then one sRGB target conversion. With zero admitted lights, visible material glow and environment reflection can still contribute. Reload material assets refreshes cached base display and receiver policy together.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Fast,
    #[default]
    Detail,
}

impl Quality {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "fast" => Ok(Self::Fast),
            "detail" => Ok(Self::Detail),
            _ => Err("Lighting quality must be fast or detail".into()),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Detail => "detail",
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Light {
    pub origin_radius: [f32; 4],
    pub intensity_cap: [f32; 4],
    pub coefficients_spot: [f32; 4],
    pub direction_inner: [f32; 4],
    pub outer_exponent_fade: [f32; 4],
}

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub entity: Option<u32>,
    pub material: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub source: Option<Source>,
    pub requested: bool,
    pub channel: crate::LightingChannel,
    pub quality: Quality,
    pub sky_missing: bool,
    pub active: bool,
    pub sky_ambient: bool,
    pub admitted_lights: usize,
    pub excluded_lights: usize,
    pub admitted_suns: usize,
    pub excluded_suns: usize,
    pub admitted_entities: Vec<u32>,
    pub admitted_receivers: usize,
    pub excluded_receivers: usize,
    pub terrain: TerrainReceivers,
    pub models: ModelReceivers,
    pub diagnostics: Vec<Diagnostic>,
    pub diagnostics_truncated: bool,
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TerrainReceivers {
    pub admitted_surfaces: usize,
    pub excluded_surfaces: usize,
    pub admitted_triangles: usize,
    pub excluded_triangles: usize,
}

impl TerrainReceivers {
    pub fn exclude_admitted(&mut self) {
        self.excluded_surfaces += self.admitted_surfaces;
        self.excluded_triangles += self.admitted_triangles;
        self.admitted_surfaces = 0;
        self.admitted_triangles = 0;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ModelReceivers {
    pub admitted_instances: usize,
    pub excluded_instances: usize,
    pub admitted_parts: usize,
    pub excluded_parts: usize,
    pub admitted_triangles: usize,
    pub excluded_triangles: usize,
}

impl ModelReceivers {
    pub fn exclude_admitted(&mut self) {
        self.excluded_instances += self.admitted_instances;
        self.excluded_parts += self.admitted_parts;
        self.excluded_triangles += self.admitted_triangles;
        self.admitted_instances = 0;
        self.admitted_parts = 0;
        self.admitted_triangles = 0;
    }
}

pub(crate) fn triangle_error(
    points: [glam::Vec3; 3],
    normals: [glam::Vec3; 3],
) -> Option<&'static str> {
    if points.iter().any(|point| {
        !point.is_finite()
            || point.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT as f32
    }) {
        return Some("Authored-light receivers must fit finite Source compile coordinates");
    }
    if normals.iter().any(|normal| {
        let squared = normal.length_squared();
        !normal.is_finite() || !squared.is_finite() || squared < 1e-12
    }) {
        return Some("Authored lighting needs finite nonzero packed normals");
    }
    let [a, b, c] = points;
    let Some(geometric) = (c - a).cross(b - a).try_normalize() else {
        return Some("Authored lighting excludes degenerate packed triangles");
    };
    if normals
        .iter()
        .any(|normal| normal.normalize().dot(geometric) <= 1e-4)
    {
        return Some("Authored lighting needs a safe common normal hemisphere on every triangle");
    }
    None
}

#[derive(Clone, Debug, Serialize)]
pub struct Source {
    pub document_generation: u64,
    pub revision: u64,
    pub render_revision: u64,
    pub scene_serial: u64,
    pub working_region_stamp: String,
    pub material_generation: u64,
}

impl Report {
    pub fn diagnostic(&mut self, entity: Option<u32>, material: Option<&str>, reason: &str) {
        if self.diagnostics.len() >= MAX_DIAGNOSTICS {
            self.diagnostics_truncated = true;
            return;
        }
        self.diagnostics.push(Diagnostic {
            entity,
            material: material.map(|name| name.chars().take(256).collect()),
            reason: reason.chars().take(512).collect(),
        });
    }
    fn terrain_summary(&self) -> String {
        format!(
            "{} admitted / {} excluded terrain surfaces ({} admitted / {} excluded drawn triangles)",
            self.terrain.admitted_surfaces,
            self.terrain.excluded_surfaces,
            self.terrain.admitted_triangles,
            self.terrain.excluded_triangles
        )
    }
    fn model_summary(&self) -> String {
        format!(
            "Model receivers: {} supported / {} excluded instances (selected parts: {} supported / {} excluded; drawn triangles: {} supported / {} excluded)",
            self.models.admitted_instances,
            self.models.excluded_instances,
            self.models.admitted_parts,
            self.models.excluded_parts,
            self.models.admitted_triangles,
            self.models.excluded_triangles
        )
    }
    pub fn summary(&self) -> String {
        let channel = self.channel.name().to_ascii_uppercase();
        if !self.requested {
            return format!("Authored lighting preview is off · {channel} channel selected");
        }
        let sky_ambient = if self.sky_ambient { "enabled" } else { "off" };
        if let Some(reason) = &self.unavailable {
            return format!(
                "{channel} lighting unavailable: {reason}\n{} admitted / {} excluded lights ({} admitted / {} excluded direct suns; sky ambient {sky_ambient}) · {} admitted / {} excluded brush receiver polygons · {} · {}",
                self.admitted_lights,
                self.excluded_lights,
                self.admitted_suns,
                self.excluded_suns,
                self.admitted_receivers,
                self.excluded_receivers,
                self.terrain_summary(),
                self.model_summary()
            );
        }
        if !self.active {
            return format!("{channel} lighting requires Textured view");
        }
        let quality = match self.quality {
            Quality::Detail => "Detail · shadows and one diffuse bounce",
            Quality::Fast => "Fast · unshadowed vertices",
        };
        let mut text = format!(
            "{channel} lighting · {quality} · {} admitted / {} excluded lights ({} admitted / {} excluded direct suns, sky ambient {sky_ambient}) · {} admitted / {} excluded brush receiver polygons · {} · {}",
            self.admitted_lights,
            self.excluded_lights,
            self.admitted_suns,
            self.excluded_suns,
            self.admitted_receivers,
            self.excluded_receivers,
            self.terrain_summary(),
            self.model_summary()
        );
        if self.admitted_lights == 0 {
            text.push_str("\nZero admitted lights: authored light contributes no radiance");
        }
        if self.sky_missing {
            text.push_str(
                "\nNo sky faces in the visible geometry. Sun and sky ambient contribute no light.",
            );
        }
        if self.excluded_lights > 0
            || self.excluded_receivers > 0
            || self.terrain.excluded_surfaces > 0
            || self.models.excluded_instances > 0
        {
            text.push_str(
                "\nPartial scene coverage; excluded receivers keep their ordinary display",
            );
        }
        for diagnostic in self.diagnostics.iter().take(2) {
            text.push_str(&format!("\n{}", diagnostic.reason));
        }
        text
    }
}

#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub lights: Vec<Light>,
    pub style_ids: Vec<u8>,
    pub patterns: source_formats::bsp::AuthoredLightStyles,
    pub report: Report,
}

impl Preview {
    pub(crate) fn write_lights(
        &self,
        output: &mut [Light; MAX_LIGHTS],
        seconds: f32,
    ) -> Result<(), String> {
        if self.style_ids.len() != self.lights.len() || self.lights.len() > output.len() {
            return Err("Authored light style count does not match the prepared lights".into());
        }
        let gains = self
            .patterns
            .gains_at(seconds)
            .map_err(|error| error.to_string())?;
        for ((light, &style), slot) in self.lights.iter().zip(&self.style_ids).zip(output) {
            let gain = gains
                .get(usize::from(style))
                .ok_or("Prepared light style is out of range")?;
            *slot = *light;
            for component in &mut slot.intensity_cap[..3] {
                *component *= *gain;
            }
        }
        Ok(())
    }
}
