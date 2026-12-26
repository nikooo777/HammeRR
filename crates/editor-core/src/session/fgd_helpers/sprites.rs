use map_core::entity_helpers::{HelperValue, MAX_HELPER_EXTENT};
use render::{
    Camera, Projection, ViewOptions,
    icons::{Blend, Instance, SpriteAppearance, SpritePlayback},
    scene_display::MAX_HDR_RADIANCE,
};
use serde::Serialize;
use source_formats::{
    fgd::Class,
    render_color::{self, RenderFx},
    vmf::Entity,
};
use std::sync::Arc;

use crate::sprite_resource::{self, MAX_REFERENCE_BYTES, preview};

use super::{super::Session, classification::Facts};

pub(super) const LIMITS: &str = concat!(
    "One sprite() on a generic point class with model(sprite). Explicit .vmt or sprites/<basename>.spr only, no dotted filename stems. Centered vp_parallel Sprite and 1–64 LDR frames. Shared limits of 64 successes/failures, 32 MiB encoded data, 64 KiB VMT, 4 MiB VTF, 512 pixels per axis and 256 admitted images. Root entities in ID order precede visible child points in expansion order. ",
    "Raw guides use unlit RGBA frame zero and positive finite Scale, with relative corners within ±65536. With authored guides enabled, set Render Mode explicitly. Modes 1, 2 and 4 multiply sampled RGBA by FX Color (editor gamma 2.2) and FX Amount once. Modes 5 and 7 use material white and sampled alpha, ignoring vertex RGBA. Render FX gates visibility. Mode 10 hides the image. ",
    "Distort and Hologram use sampled jitter for the FX blend. Hologram fades with forward camera depth. Sprite brightness still uses FX Amount. Explode has no extra sprite effect. ",
    "Modes 3 and 9 require env_sprite and Perspective. Displayed means eligible to draw. Settled visibility uses the proxy's coverage against preview depth and screen edges, without query latency, temporal fades or player zoom. Missing GlowProxySize defaults to 2. Multiplayer delivery clamps and rounds to whole units from 1 to 64. Modulation RGBA and world size precede glow adjustments. RGB uses FX blend, visibility and distance falloff. Mode 3 scales size by distance/200. Mode 9 keeps world size. Constant glow uses FX Amount in place of falloff and keeps world size in both modes. ",
    "Only env_sprite samples spawn state and animation. Missing Scale and Framerate start at zero. Server scale clamps to 0–64 and multiplayer snapshots use 0.25–64 in quarter steps. Named sprites require Start on. Play Once hides after the last frame. Material time samples one elapsed update from frame zero at 0–60 fps, with 20-bit frame delivery. Ordinary loops require at least three frames and wrap past the final frame index using that index as the period. No tick history, interpolation, I/O or orientation variants. ",
    "Unsupported appearance retains a diagnosed raw image when sizing permits. HDRColorScale applies to RGB only in active HDR before exposure and tone mapping. Raw images stay in display space. Center-depth order within each pass, no depth writes or fog. Sprites is independent of Entity icons. FGD bounds, picking and selection stay unchanged."
);

#[derive(Debug, Clone, Serialize)]
pub struct Input {
    pub property: &'static str,
    pub property_type: Option<String>,
    pub raw: Option<String>,
    pub raw_truncated: bool,
    pub value_source: &'static str,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BlendPreview {
    pub requested: bool,
    pub appearance_supported: bool,
    pub applied: bool,
    pub effective_policy: &'static str,
    pub rendermode: Input,
    pub rendercolor: Input,
    pub renderamt: Input,
    pub renderfx: Input,
    pub hdrcolorscale: Input,
    pub glowproxysize: Option<Input>,
    pub glow_proxy_radius: Option<u8>,
    pub evaluated_guide_mode: Option<u8>,
    pub frame_index: Option<u16>,
    pub material_animation_time: Option<f32>,
    pub fx_blend: Option<u8>,
    pub modulation_rgba: Option<[u8; 4]>,
    pub effective_hdr_color_scale: Option<f32>,
    pub error: Option<String>,
    pub alpha_policy: &'static str,
    pub color_policy: &'static str,
    pub depth_policy: &'static str,
    #[serde(skip)]
    pub(super) appearance: Option<SpriteAppearance>,
}

fn byte(input: &Input) -> Result<u8, String> {
    if let Some(error) = &input.error {
        return Err(error.clone());
    }
    if input
        .property_type
        .as_deref()
        .is_some_and(|kind| !["integer", "choices", "string"].contains(&kind))
    {
        return Err(format!(
            "{} requires an integer, choices or string property",
            input.property
        ));
    }
    input
        .raw
        .as_deref()
        .and_then(|raw| raw.trim().parse::<u8>().ok())
        .ok_or_else(|| {
            format!(
                "{} requires one explicit or FGD-default integer byte",
                input.property
            )
        })
}

fn env_sprite(entity: &Entity) -> bool {
    entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("env_sprite"))
}

impl BlendPreview {
    fn resolve(class: &Class, entity: &Entity, requested: bool) -> Self {
        let mut report = Self {
            requested,
            appearance_supported: false,
            applied: false,
            effective_policy: "raw_rgba",
            rendermode: Input::resolve(class, entity, "rendermode"),
            rendercolor: Input::resolve(class, entity, "rendercolor"),
            renderamt: Input::resolve(class, entity, "renderamt"),
            renderfx: Input::resolve(class, entity, "renderfx"),
            hdrcolorscale: Input::resolve(class, entity, "HDRColorScale"),
            glowproxysize: None,
            glow_proxy_radius: None,
            evaluated_guide_mode: None,
            frame_index: None,
            material_animation_time: None,
            fx_blend: None,
            modulation_rgba: None,
            effective_hdr_color_scale: None,
            error: None,
            alpha_policy: "texture_alpha",
            color_policy: "raw_display_space_no_fog",
            depth_policy: "tested_against_existing_scene_depth_no_depth_writes_sorted_guide_centers",
            appearance: None,
        };
        if !requested {
            return report;
        }
        let result = report.admit(class, entity);
        report.appearance_supported = result.is_ok();
        report.error = result.err();
        report
    }

    fn admit(&mut self, class: &Class, entity: &Entity) -> Result<(), String> {
        let mode = byte(&self.rendermode)?;
        if self.rendermode.value_source != "authored" {
            return Err("Set Render Mode explicitly to preview the sprite appearance".into());
        }
        self.evaluated_guide_mode = Some(mode);
        let blend = match mode {
            render_color::COLOR | render_color::TEXTURE | render_color::SOLID => Blend::Alpha,
            render_color::ADDITIVE | render_color::ADDITIVE_FRAME_BLEND => Blend::Additive,
            render_color::GLOW | render_color::WORLD_GLOW => {
                if !env_sprite(entity) {
                    return Err("Glow preview requires env_sprite".into());
                }
                let input = Input::lookup(class, entity, "GlowProxySize", false);
                let radius = self.glowproxysize.insert(input).proxy_radius()?;
                self.glow_proxy_radius = Some(radius);
                Blend::Glow {
                    radius,
                    world: mode == render_color::WORLD_GLOW,
                }
            }
            render_color::NONE => return Ok(()),
            _ => {
                return Err(format!(
                    "Sprite Render Mode {mode} has no appearance preview"
                ));
            }
        };
        if let Some(error) = &self.rendercolor.error {
            return Err(error.clone());
        }
        if self
            .rendercolor
            .property_type
            .as_deref()
            .is_some_and(|kind| !["color255", "string"].contains(&kind))
        {
            return Err("rendercolor requires a color255 or string property".into());
        }
        let color = render_color::sprite_rgb(
            self.rendercolor
                .raw
                .as_deref()
                .ok_or("Missing sprite FX Color")?,
        )?;
        let hdr_color_scale = match self.hdr_scale() {
            Ok(scale) => Some(scale),
            Err(error) => {
                self.hdrcolorscale.error = Some(error);
                None
            }
        };
        self.appearance = Some(SpriteAppearance {
            entity: entity.id,
            blend,
            color,
            amount: byte(&self.renderamt)?,
            fx: RenderFx::parse(byte(&self.renderfx)?)?,
            hdr_color_scale,
            playback: None,
        });
        Ok(())
    }

    fn hdr_scale(&self) -> Result<f32, String> {
        let value = self.hdrcolorscale.scalar()?.ok_or_else(|| {
            format!("HDRColorScale requires a finite value from 0 to {MAX_HDR_RADIANCE}")
        })?;
        Ok(value as f32)
    }
}

impl Input {
    fn resolve(class: &Class, entity: &Entity, key: &'static str) -> Self {
        Self::lookup(class, entity, key, true)
    }

    fn lookup(class: &Class, entity: &Entity, key: &'static str, defaults: bool) -> Self {
        let value = HelperValue::resolve(class, entity, key, defaults);
        let property = value.property;
        let raw = value.raw;
        let error = if value.duplicate {
            Some(format!("Duplicate {key} values are ambiguous"))
        } else if raw.is_some_and(|raw| raw.len() > MAX_REFERENCE_BYTES) {
            Some(format!("{key} exceeds 256 bytes"))
        } else {
            None
        };
        Self {
            property: key,
            property_type: property.map(|property| preview(&property.kind, MAX_REFERENCE_BYTES)),
            raw: raw.map(|raw| preview(raw, MAX_REFERENCE_BYTES)),
            raw_truncated: raw.is_some_and(|raw| raw.len() > MAX_REFERENCE_BYTES),
            value_source: value.source,
            error,
        }
    }

    fn scalar(&self) -> Result<Option<f64>, String> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let Some(raw) = &self.raw else {
            return Ok(None);
        };
        if self
            .property_type
            .as_deref()
            .is_some_and(|kind| !["string", "float", "integer"].contains(&kind))
        {
            return Err(format!(
                "{} requires a scalar string, float or integer property",
                self.property
            ));
        }
        source_formats::entity_resources::sprite_scalar(self.property, raw).map(Some)
    }

    fn proxy_radius(&mut self) -> Result<u8, String> {
        let value = self
            .scalar()
            .inspect_err(|error| self.error = Some(error.clone()))?;
        let Some(value) = value else {
            self.value_source = "native_default";
            return Ok(2);
        };
        let code = ((value as f32).clamp(1.0, 64.0) - 1.0).round_ties_even();
        Ok(code as u8 + 1)
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Spawn {
    pub framerate: f32,
    pub framerate_source: &'static str,
    pub spawnflags: u32,
    pub named: bool,
    pub starts_on: bool,
    pub play_once: bool,
    pub server_scale: f32,
}

impl Spawn {
    fn resolve(class: &Class, entity: &Entity, scale: &Input) -> Result<Self, String> {
        const START_ON: u32 = 1;
        const PLAY_ONCE: u32 = 2;
        const TEMPORARY: u32 = 0x8000;
        let rate = Input::lookup(class, entity, "framerate", false);
        let framerate = rate.scalar()?.unwrap_or(0.0);
        let flags = Input::lookup(class, entity, "spawnflags", false);
        if let Some(error) = flags.error {
            return Err(error);
        }
        if flags.raw.is_some()
            && flags
                .property_type
                .as_deref()
                .is_some_and(|kind| !["flags", "integer", "string"].contains(&kind))
        {
            return Err("Sprite spawnflags requires a flags, integer or string property".into());
        }
        let spawnflags = flags
            .raw
            .as_deref()
            .map_or(Ok(0), |raw| raw.trim().parse::<u32>())
            .map_err(|_| "Sprite spawnflags must be an unsigned integer")?;
        let unknown = spawnflags & !(START_ON | PLAY_ONCE | TEMPORARY);
        if unknown != 0 {
            return Err(format!(
                "Sprite spawnflags include unsupported bits {unknown:#x}"
            ));
        }
        let named = entity
            .properties
            .unique("targetname")?
            .is_some_and(|name| !name.is_empty());
        Ok(Self {
            framerate: framerate as f32,
            framerate_source: if rate.raw.is_some() {
                "authored"
            } else {
                "native_default"
            },
            spawnflags,
            named,
            starts_on: !named || spawnflags & START_ON != 0,
            play_once: spawnflags & PLAY_ONCE != 0,
            server_scale: (scale.scalar()?.unwrap_or(0.0) as f32).clamp(0.0, 64.0),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub source_kind: &'static str,
    pub declaration_supported: bool,
    pub model: Input,
    pub scale: Input,
    pub resolved_vmt: Option<String>,
    pub scale_value: Option<f32>,
    pub spawn: Option<Spawn>,
    pub world_size: Option<[f32; 2]>,
    pub image: Option<render::icons::Report>,
    pub blend_preview: BlendPreview,
    pub state: &'static str,
    pub displayed: bool,
    pub suppression_reason: Option<&'static str>,
    pub error: Option<String>,
    pub orientation_policy: &'static str,
    pub rendering_policy: &'static str,
    pub size_policy: &'static str,
    pub runtime_fields_evaluated: bool,
    pub unevaluated_runtime_fields: Vec<&'static str>,
    #[serde(skip)]
    origin: Option<glam::Vec3>,
}

impl Report {
    pub(super) fn frame(mut self, view: &ViewOptions, camera: &Camera, hdr: bool) -> Self {
        if !self.displayed {
            return self;
        }
        let preview = &mut self.blend_preview;
        preview.frame_index = Some(0);
        let Some(sprite) = preview.appearance else {
            return self;
        };
        if matches!(sprite.blend, Blend::Glow { .. })
            && camera.projection != Projection::Perspective
        {
            preview.appearance_supported = false;
            preview.error = Some("Glow preview requires Perspective".into());
            return self;
        }
        let origin = self.origin.expect("displayed Sprite origin was admitted");
        let Some(frame) = sprite.frame(view, camera, origin, hdr) else {
            preview.appearance_supported = false;
            preview.error.clone_from(&preview.hdrcolorscale.error);
            return self;
        };
        preview.applied = true;
        preview.frame_index = (!frame.finished).then_some(frame.index);
        preview.material_animation_time = Some(view.material_animation_time);
        preview.fx_blend = Some(frame.fx_blend);
        preview.modulation_rgba = Some(frame.modulation);
        preview.effective_hdr_color_scale = frame.hdr_color_scale;
        let suppression = frame.suppression_reason();
        self.runtime_fields_evaluated = true;
        self.unevaluated_runtime_fields.retain(|key| match *key {
            "renderamt" | "renderfx" => false,
            "rendercolor" => frame.blend == Blend::Additive,
            "HDRColorScale" => !hdr,
            "glow_visibility" => {
                suppression.is_some() || !matches!(frame.blend, Blend::Glow { .. })
            }
            "animation" => sprite.playback.is_none(),
            _ => true,
        });
        match frame.blend {
            Blend::Alpha => {
                preview.effective_policy = "authored_translucent";
                preview.alpha_policy = "texture_alpha_times_fx_amount";
                preview.color_policy = "texture_rgb_times_fx_color_gamma_2_2";
                self.rendering_policy = "authored_sprite_src_alpha_one_minus_src_alpha_no_fog";
            }
            Blend::Additive => {
                preview.effective_policy = "authored_additive";
                preview.alpha_policy = "texture_alpha_preserve_destination_alpha";
                preview.color_policy = "material_white_ignores_vertex_rgba";
                self.rendering_policy = "authored_additive_rgb_src_alpha_one_editor_image_no_fog";
            }
            Blend::Glow { world, .. } => {
                preview.effective_policy = if world {
                    "authored_world_glow"
                } else {
                    "authored_glow"
                };
                preview.alpha_policy = "texture_alpha_times_fx_amount";
                preview.color_policy = if sprite.fx == RenderFx::ConstantGlow {
                    "fx_color_times_fx_blend_times_fx_amount_times_settled_visibility"
                } else {
                    if !world {
                        self.size_policy = "base_multiplayer_size_before_distance_over_200";
                    }
                    "fx_color_times_fx_blend_times_distance_falloff_times_settled_visibility"
                };
                preview.depth_policy =
                    "settled_proxy_tests_scene_depth_sprite_no_depth_test_or_writes";
                self.rendering_policy = "authored_glow_rgb_src_alpha_one_no_fog";
            }
        }
        if let Some(reason) = suppression {
            self.state = "suppressed";
            self.displayed = false;
            self.suppression_reason = Some(reason);
        }
        if let Some(image) = &mut self.image {
            image.size_policy = self.size_policy;
            image.rendering_policy = self.rendering_policy;
            image.displayed = self.displayed;
            image.suppression_reason = self.suppression_reason;
        }
        self
    }
}

fn orientation(class: &Class, entity: &Entity) -> Result<(), String> {
    for (key, count) in [("angles", 3), ("angle", 1)] {
        let input = Input::resolve(class, entity, key);
        if let Some(error) = input.error {
            return Err(error);
        }
        if let Some(raw) = input.raw {
            let mut values = raw.split_whitespace();
            for _ in 0..count {
                let value = values.next().and_then(|value| value.parse::<f64>().ok());
                if value != Some(0.0) {
                    return Err(format!(
                        "Sprite resource guide requires zero finite {key}; orientation variants are unsupported"
                    ));
                }
            }
            if values.next().is_some() {
                return Err(format!(
                    "Sprite resource guide requires {count} zero {key} components"
                ));
            }
        }
    }
    for key in ["parentname", "parent"] {
        let input = Input::resolve(class, entity, key);
        if let Some(error) = input.error {
            return Err(error);
        }
        if input.raw.is_some_and(|raw| !raw.trim().is_empty()) {
            return Err("Parented Sprite resource guides are unsupported".into());
        }
    }
    Ok(())
}

fn resolve_spawn_and_scale(
    report: &mut Report,
    class: &Class,
    entity: &Entity,
) -> Result<f32, String> {
    if report.blend_preview.appearance.is_some() && env_sprite(entity) {
        let scale = Input::lookup(class, entity, "scale", false);
        match Spawn::resolve(class, entity, &scale) {
            Ok(spawn) => {
                report.scale = scale;
                report.spawn = Some(spawn);
                report.size_policy = "texture_pixels_times_multiplayer_scale";
                report
                    .unevaluated_runtime_fields
                    .retain(|key| *key != "enable_state");
                return Ok(SpriteAppearance::received_scale(spawn.server_scale));
            }
            Err(error) => {
                report.blend_preview.appearance = None;
                report.blend_preview.appearance_supported = false;
                report.blend_preview.error = Some(error);
            }
        }
    }
    report
        .scale
        .scalar()?
        .filter(|&value| value > 0.0)
        .map(|value| value as f32)
        .ok_or_else(|| "Raw Sprite resource sizing requires a positive finite Scale".into())
}

pub(super) fn row(
    session: &Session,
    class: &Class,
    entity: &Entity,
    facts: &Facts,
    view: (bool, bool, bool),
    displayed: usize,
) -> (Report, Option<Instance>) {
    let (report, mut instance) = resolve(session, class, entity, facts, view, displayed);
    if instance.is_none()
        && view.0
        && facts.point
        && facts.valid_origin
        && !facts.hidden
        && !facts.outside
        && report.suppression_reason.is_none()
        && let Some(error) = &report.error
    {
        let image = report.image.clone().unwrap_or_else(|| {
            render::icons::Report::failure(
                report.resolved_vmt.as_deref().unwrap_or_default(),
                "unavailable",
                error,
            )
        });
        instance = Some(Instance {
            center: entity.origin().unwrap().as_vec3().to_array(),
            world_size: [0.0; 2],
            asset: Arc::new(render::icons::Asset {
                id: 0,
                report: image,
                material: None,
            }),
            sprite: None,
        });
    }
    (report, instance)
}

pub(in crate::session) fn reference_row(
    session: &Session,
    entity: &Entity,
    invalid_size: bool,
    view: ViewOptions,
    displayed: usize,
    admit: bool,
) -> Result<(Report, Option<Instance>), &'static str> {
    let class = session
        .definitions()
        .class(entity.classname().unwrap_or_default())
        .ok_or("Load an FGD with a matching sprite definition to preview this sprite")?;
    let facts = Facts::for_entity(entity, class, invalid_size);
    Ok(resolve(
        session,
        class,
        entity,
        &facts,
        (view.sprite_resources, view.additive_sprite_guides, admit),
        displayed,
    ))
}

fn resolve(
    session: &Session,
    class: &Class,
    entity: &Entity,
    facts: &Facts,
    view: (bool, bool, bool),
    displayed: usize,
) -> (Report, Option<Instance>) {
    let (enabled, additive, admit) = view;
    let declarations = class
        .helpers
        .iter()
        .filter(|helper| helper.name == "sprite")
        .take(2)
        .collect::<Vec<_>>();
    let supported = declarations.len() == 1
        && declarations[0].arguments.is_empty()
        && sprite_resource::is_source(Some(class));
    let mut report = Report {
        source_kind: "sprite_resource",
        declaration_supported: supported,
        model: Input::resolve(class, entity, "model"),
        scale: Input::resolve(class, entity, "scale"),
        resolved_vmt: None,
        scale_value: None,
        origin: None,
        spawn: None,
        world_size: None,
        image: None,
        blend_preview: BlendPreview::resolve(class, entity, additive),
        state: "unsupported",
        displayed: false,
        suppression_reason: None,
        error: None,
        orientation_policy: "live_camera_right_up",
        rendering_policy: "unlit_rgba_editor_image_no_fog",
        size_policy: "texture_pixels_times_positive_scale",
        runtime_fields_evaluated: false,
        unevaluated_runtime_fields: vec![
            "rendermode",
            "rendercolor",
            "renderamt",
            "renderfx",
            "HDRColorScale",
            "glow_visibility",
            "animation",
            "enable_state",
            "io",
        ],
    };
    if report.blend_preview.evaluated_guide_mode.is_some() {
        report
            .unevaluated_runtime_fields
            .retain(|key| *key != "rendermode");
    }
    if !supported {
        report.error = Some("Exactly one zero-argument sprite() declaration and model(sprite) property are required".into());
        return (report, None);
    }
    if let Some((_, error)) = compiler::instances::unresolved_parameter(entity) {
        report.state = "unavailable";
        report.error = Some(preview(&error, 512));
        return (report, None);
    }
    let path = report.model.error.clone().map_or_else(
        || {
            report
                .model
                .raw
                .as_deref()
                .ok_or_else(|| "Sprite Name is missing".to_owned())
                .and_then(sprite_resource::material_path)
        },
        Err,
    );
    match path {
        Ok(path) => report.resolved_vmt = Some(path),
        Err(error) => {
            report.state = "unavailable";
            report.error = Some(preview(&error, 512));
            return (report, None);
        }
    }
    let no_render = report.blend_preview.evaluated_guide_mode == Some(render_color::NONE);
    if !no_render {
        match orientation(class, entity)
            .and_then(|()| resolve_spawn_and_scale(&mut report, class, entity))
        {
            Ok(scale) => report.scale_value = Some(scale),
            Err(error) => {
                report.state = "unavailable";
                report.error = Some(preview(&error, 512));
                return (report, None);
            }
        }
    }
    report.suppression_reason = if !facts.point {
        Some("brush_or_nonpoint")
    } else if entity
        .classname()
        .is_some_and(|name| name.eq_ignore_ascii_case("env_sprite_oriented"))
    {
        Some("oriented_sprite")
    } else if facts.light {
        Some("specialized_light")
    } else if facts.rope {
        Some("specialized_rope")
    } else if facts.loaded {
        Some("loaded_model")
    } else if class.helpers.iter().any(|helper| {
        ["studio", "studioprop", "model", "decal", "overlay"].contains(&helper.name.as_str())
    }) {
        Some("specialized_helper")
    } else if facts.invalid_size {
        Some("invalid_fgd_size")
    } else if facts.hidden {
        Some("authored_hidden")
    } else if facts.editor_hidden {
        Some("editor_hidden")
    } else if facts.outside {
        Some("outside_working_region")
    } else if !facts.valid_origin {
        Some("invalid_origin")
    } else if !enabled {
        Some("view_disabled")
    } else if no_render || report.spawn.is_some_and(|spawn| !spawn.starts_on) {
        let (policy, reason) = if no_render {
            ("authored_no_render", "render_mode_none")
        } else {
            ("authored_start_off", "sprite_starts_off")
        };
        report.blend_preview.applied = true;
        report.blend_preview.effective_policy = policy;
        report.blend_preview.alpha_policy = "no_draw";
        report.blend_preview.color_policy = "no_draw";
        report.blend_preview.depth_policy = "no_draw";
        report.rendering_policy = policy;
        report.runtime_fields_evaluated = true;
        Some(reason)
    } else if displayed >= render::icons::MAX_INSTANCES {
        Some("scene_image_limit")
    } else {
        None
    };
    if report.suppression_reason.is_some() {
        report.state = "suppressed";
        if report.suppression_reason == Some("view_disabled")
            && let Some(image) = session
                .materials
                .icons
                .cached_material_report(report.resolved_vmt.as_deref().unwrap())
            && image.error.is_some()
        {
            report.state = "unavailable";
            report.error.clone_from(&image.error);
            report.image = Some(image);
        }
        return (report, None);
    }
    if !admit {
        if let Some(image) = session
            .materials
            .icons
            .cached_material_report(report.resolved_vmt.as_deref().unwrap())
        {
            report.state = image.status;
            report.error.clone_from(&image.error);
            report.image = Some(image);
        } else {
            report.state = "not_loaded";
            report.suppression_reason = Some("admission_deferred");
        }
        return (report, None);
    }
    let asset = session
        .materials
        .icons
        .load_material_path(&session.game, report.resolved_vmt.as_deref().unwrap());
    let mut image = asset.report.clone();
    image.size_policy = report.size_policy;
    report.state = image.status;
    report.error.clone_from(&image.error);
    if asset.material.is_none() {
        report.image = Some(image);
        return (report, None);
    }
    let scale = report
        .scale_value
        .expect("drawable Sprite scale was resolved");
    let size = [image.width as f32 * scale, image.height as f32 * scale];
    let half_diagonal = size[0].hypot(size[1]) * 0.5;
    let center = entity.origin().unwrap().as_vec3();
    if size
        .iter()
        .any(|size| !size.is_finite() || *size <= 0.0 || *size * 0.5 <= 0.0)
        || !half_diagonal.is_finite()
        || f64::from(half_diagonal) > MAX_HELPER_EXTENT
        || !(center + glam::Vec3::splat(half_diagonal)).is_finite()
        || !(center - glam::Vec3::splat(half_diagonal)).is_finite()
    {
        report.state = "unavailable";
        report.error = Some("Sprite resource sizing must remain finite and positive in native precision with all relative corner extents within ±65536".into());
        report.image = Some(image);
        return (report, None);
    }
    report.world_size = Some(size);
    report.origin = Some(center);
    report.displayed = true;
    if let (Some(spawn), Some(sprite)) = (report.spawn, &mut report.blend_preview.appearance) {
        sprite.playback = Some(SpritePlayback {
            frames: image.frames,
            framerate: spawn.framerate,
            play_once: spawn.play_once,
        });
    }
    let sprite = report.blend_preview.appearance;
    image.world_size = size;
    image.displayed = true;
    report.image = Some(image);
    (
        report,
        Some(Instance {
            center: center.to_array(),
            world_size: size,
            asset,
            sprite,
        }),
    )
}
