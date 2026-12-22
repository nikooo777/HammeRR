use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct InspectCompiledVisibilityArgs {
    pub build_token: Option<String>,
    /// Includes position {source:{kind:position,position:[x,y,z]}} or position {source:{kind:camera}}; both require a retained build token.
    pub target: Option<crate::session::compiled_visibility::Target>,
    pub kind: Option<crate::session::compiled_visibility::Kind>,
    pub offset: Option<usize>,
    pub visibility_offset: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct FrameCompiledVisibilityArgs {
    pub build_token: String,
    pub target: crate::session::compiled_visibility::Target,
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct SetCompiledVisibilityOverlayArgs {
    pub build_token: Option<String>,
    pub target: Option<crate::session::compiled_visibility::Target>,
    /// Defaults to selected; destinations draws the complete native PVS/PAS world-leaf bounds set, capped at 512 leaves.
    #[serde(default)]
    pub mode: crate::session::compiled_visibility::GuideMode,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct InspectSkyAssetsArgs {}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct InspectCompiledWorldLightsArgs {
    /// Opaque successful-build token; required for nonzero offsets.
    pub build_token: Option<String>,
    /// ldr (default) or hdr; unavailable channels never fall back.
    pub channel: Option<String>,
    pub offset: Option<usize>,
    /// 1–64 native records; default 64.
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct FrameCompiledWorldLightArgs {
    pub build_token: String,
    pub channel: String,
    pub ordinal: usize,
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct SelectCompiledWorldLightSourceArgs {
    pub build_token: String,
    pub channel: String,
    pub ordinal: usize,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct SelectCompiledPropSourceArgs {
    pub build_token: String,
    /// Native zero-based static-prop ordinal from inspect_baked_prop_vertices.
    pub prop: u32,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct InspectBakedLightmapsArgs {
    pub channel: Option<String>,
    pub face: Option<usize>,
    pub source: Option<crate::session::baked_lightmaps::SourceReference>,
    #[serde(default)]
    pub selected_authored_face: bool,
    pub contributor_offset: Option<usize>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub style_index: Option<usize>,
    pub map_index: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct FrameCompiledPropOriginArgs {
    pub build_token: String,
    /// Native zero-based static-prop ordinal, including disabled/non-baked receivers.
    pub prop: u32,
    /// Finite viewport aspect from 0.01 through 100; default 1.
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct InspectBakedPropVerticesArgs {
    /// Opaque successful-build token; required for explicit prop/section or nonzero page offsets.
    pub build_token: Option<String>,
    /// ldr (default) or hdr; absent HDR never falls back to LDR.
    pub channel: Option<String>,
    /// Native zero-based sprp ordinal, including disabled-prop holes; not an authored entity ID.
    pub prop: Option<u32>,
    /// Ordered VHV hardware section index, not an MDL mesh number.
    pub section: Option<usize>,
    pub prop_offset: Option<usize>,
    /// 1–32 compiled props; default 32.
    pub prop_limit: Option<usize>,
    pub section_offset: Option<usize>,
    /// 1–32 hardware sections; default 32.
    pub section_limit: Option<usize>,
    pub vertex_offset: Option<usize>,
    /// 1–256 stored color rows within one section; default 256.
    pub vertex_limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PointfileLoadArgs {
    pub(in crate::mcp) path: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PointfileQueryArgs {
    #[serde(default)]
    pub(in crate::mcp) offset: usize,
    pub(in crate::mcp) limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PointfileTokenArgs {
    pub(in crate::mcp) token: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PointfileActionArgs {
    pub(in crate::mcp) token: Option<String>,
    pub(in crate::mcp) aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PointfileNavigateArgs {
    pub(in crate::mcp) index: usize,
    pub(in crate::mcp) token: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraSpec {
    /// "perspective", "top" (XY), "front" (XZ), or "side" (YZ).
    pub projection: Option<String>,
    /// Vertical span in Hammer units for a planar view, from 1 to 131072.
    pub ortho_height: Option<f32>,
    /// World-space center for a planar view; use position for perspective.
    pub center: Option<[f32; 3]>,
    /// Frame these objects (ids). Viewed from the editor camera's direction.
    pub focus: Option<Vec<String>>,
    /// Eye position [x, y, z].
    pub position: Option<[f32; 3]>,
    /// Point to look at from `position`; overrides yaw/pitch.
    pub look_at: Option<[f32; 3]>,
    /// Heading in degrees; 0 looks along +X, 90 along +Y.
    pub yaw: Option<f32>,
    /// Degrees above the horizon; negative looks down.
    pub pitch: Option<f32>,
    /// Vertical field of view in degrees; finite values clamp to 10–150.
    pub fov: Option<f32>,
}

impl CameraSpec {
    /// Starts from the editor camera and applies the given overrides.
    pub(in crate::mcp) fn resolve(&self, session: &Session, aspect: f32) -> Result<Camera, String> {
        self.resolve_with_instance_contents(session, aspect, None, None)
    }

    pub(in crate::mcp) fn resolve_with_instance_contents(
        &self,
        session: &Session,
        aspect: f32,
        instance_contents: Option<bool>,
        rope_preview: Option<bool>,
    ) -> Result<Camera, String> {
        self.resolve_from_camera(
            session,
            session.camera(),
            aspect,
            instance_contents,
            rope_preview,
        )
    }

    pub(in crate::mcp) fn resolve_for_pane(
        &self,
        session: &Session,
        pane: usize,
        aspect: f32,
        instance_contents: Option<bool>,
        rope_preview: Option<bool>,
    ) -> Result<Camera, String> {
        self.resolve_from_camera(
            session,
            session.view_pane_camera(pane)?,
            aspect,
            instance_contents,
            rope_preview,
        )
    }

    fn resolve_from_camera(
        &self,
        session: &Session,
        base: Camera,
        aspect: f32,
        instance_contents: Option<bool>,
        rope_preview: Option<bool>,
    ) -> Result<Camera, String> {
        if [self.fov, self.yaw, self.pitch, self.ortho_height]
            .into_iter()
            .flatten()
            .any(|value| !value.is_finite())
            || [self.position, self.center, self.look_at]
                .into_iter()
                .flatten()
                .any(|point| !Vec3::from_array(point).is_finite())
        {
            return Err("Camera coordinates and angles must be finite".into());
        }
        let mut camera = if let Some(projection) = &self.projection {
            let projection = Projection::parse(projection)
                .ok_or("projection must be perspective, top, front or side")?;
            if projection == base.projection {
                base
            } else {
                session.camera_for_projection(projection)
            }
        } else {
            base
        };
        if let Some(height) = self.ortho_height {
            if !height.is_finite()
                || !(Camera::MIN_ORTHO_HEIGHT..=Camera::MAX_ORTHO_HEIGHT).contains(&height)
            {
                return Err("ortho_height must be between 1 and 131072 units".into());
            }
            camera.ortho_height = height;
        }
        if let Some(fov) = self.fov {
            camera.fov_y_degrees = fov.clamp(10.0, 150.0);
        }
        if let Some(focus) = &self.focus {
            let ids = parse_ids(focus)?;
            let (lo, hi) = session
                .framing_bounds_with_rope_preview(
                    session.render_document(),
                    &ids,
                    instance_contents,
                    rope_preview,
                )
                .ok_or("focus objects have no bounds")?;
            let camera = camera.frame_bounds(lo.as_vec3(), hi.as_vec3(), aspect);
            camera.validate(aspect)?;
            return Ok(camera);
        }
        if let Some(center) = self.center {
            if camera.projection == Projection::Perspective || self.position.is_some() {
                return Err(
                    "center requires a planar view and cannot be combined with position".into(),
                );
            }
            camera = Camera::planar(
                camera.projection,
                Vec3::from_array(center),
                camera.ortho_height,
            );
        }
        if let Some(p) = self.position {
            camera.position = Vec3::from_array(p);
        }
        if camera.projection != Projection::Perspective {
            if self.look_at.is_some() || self.yaw.is_some() || self.pitch.is_some() {
                return Err(
                    "Planar views have fixed axes; use center, position and ortho_height".into(),
                );
            }
            camera.validate(aspect)?;
            return Ok(camera);
        }
        if let Some(target) = self.look_at {
            let fov = camera.fov_y_degrees;
            camera = Camera::checked_looking_at(camera.position, Vec3::from_array(target))?;
            camera.fov_y_degrees = fov;
        } else {
            camera.yaw_degrees = self.yaw.unwrap_or(camera.yaw_degrees);
            camera.pitch_degrees = self
                .pitch
                .unwrap_or(camera.pitch_degrees)
                .clamp(-89.0, 89.0);
        }
        camera.validate(aspect)?;
        Ok(camera)
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FrameArgs {
    /// Viewport width divided by height; defaults to 1 for conservative framing.
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct VolumeFrameArgs {
    pub token: String,
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FacePreviewArgs {
    /// Optional guard from get_face_selection.preview_token; rejects a replaced preview.
    pub token: Option<String>,
}

pub(in crate::mcp) fn shared_view_state(session: &crate::session::Session) -> Value {
    let mut state = view_state(session.view());
    state["material_playback"] = json!(session.material_playing());
    state["flat_surface"] = json!(session.flat_surface().name());
    state
}

pub(in crate::mcp) fn view_state(view: ViewOptions) -> Value {
    let (scene_display, scene_exposure_ev) = match view.scene_display {
        render::SceneDisplay::Legacy => ("legacy", None),
        render::SceneDisplay::Hdr { exposure_ev } => ("hdr", Some(exposure_ev)),
    };
    json!({"scene_display":scene_display,"scene_exposure_ev":scene_exposure_ev,"instance_contents": view.instance_contents,"lighting_preview":view.lighting_preview,"lighting_channel":view.lighting_channel.name(),"lighting_sky_ambient":view.lighting_sky_ambient,"lighting_quality":view.lighting_quality.name(),"lighting_exposure_ev":view.lighting_exposure_ev,"material_animation_time":view.material_animation_time,"fx_entity_index":view.fx_entity_index,"fx_updates":view.fx_updates,"fx_jitter":view.fx_jitter,"fx_warp":{"kind":view.fx_shape.warp.name(),"value":view.fx_shape.value},"fx_age_ms":view.fx_shape.age_ms,"particle_preview":view.particle_preview.name(),"particle_time":view.particle_time,"normal_maps":view.normal_maps,"surface_shading":view.surface_shading,"tool_textures":view.tool_textures,"sky_preview":view.sky_preview,"sky3d_preview":view.sky3d_preview,"sky_fog_initial_radial_context":view.sky_fog_initial_radial_context.name(),"sky_channel":view.sky_channel.name(),"sky_exposure_ev":view.sky_exposure_ev,"rope_preview":view.rope_preview,"selection_outlines":view.selection_outlines,"selection_tint":view.selection_tint,"entity_images":view.entity_images,"additive_sprite_guides":view.additive_sprite_guides,"entity_model_guides":view.entity_model_guides,"authored_models":view.authored_models,"sprite_resources":view.sprite_resources,"entity_helpers":view.entity_helpers,"selection_bounds":view.selection_bounds,"fog":fog_parameters(view),"leak_path":view.leak_path,"surface":view.surface.name(),"smoothing_group":view.smoothing_group})
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(in crate::mcp) struct PickClipPointArgs {
    pub(in crate::mcp) x: f64,
    pub(in crate::mcp) y: f64,
    pub(in crate::mcp) width: Option<u32>,
    pub(in crate::mcp) height: Option<u32>,
    pub(in crate::mcp) camera: Option<CameraSpec>,
    pub(in crate::mcp) snapshot: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepeatArrayArgs {
    /// Source objects; defaults to the selection. At most 16 distinct objects.
    pub ids: Option<Vec<String>>,
    /// Additional copies, excluding originals: 1–64, within the generated-object/side limits.
    pub count: u32,
    /// "world" (default) or "local". Local uses the first original source in stable object-ID order (brushes before entities), with the same frame for every copy.
    pub space: Option<String>,
    /// XYZ translation step in the chosen frame; copy n moves by n times this step.
    pub translation: Option<[f64; 3]>,
    /// XYZ degree step in the chosen frame; copy n rotates by n times this step about the fixed world pivot.
    pub rotation: Option<[f64; 3]>,
    /// Positive XYZ scale factors per copy, default [1,1,1]. Copy n uses factor^n before rotation/translation. Plain point origins follow XYZ scaling; authored MDL models require uniform factors and supported native modelscale. Static/detail model resizing is unsupported.
    pub scale: Option<[f64; 3]>,
    /// selection_center, selection_bottom, current_transform_pivot or custom_world_point. Omitted with no pivot uses the selection center; omitted with pivot preserves the legacy custom-world-point request.
    pub pivot_source: Option<crate::session::repeat::PivotSource>,
    /// Fixed world point for custom_world_point; required for that source and incompatible with other explicit sources.
    pub pivot: Option<[f64; 3]>,
    /// Keep textures attached to copied geometry. Defaults to true.
    pub texture_lock: Option<bool>,
    /// Naming and internal/external reference policies. Omitted policies retain source_suffix names, remapped internal links and unchanged external links.
    #[serde(default)]
    pub policies: crate::session::repeat::Policies,
    /// Latest get_repeat_array.snapshot. Invalid/stale requests retain the current draft.
    pub snapshot: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurfaceScatterArgs {
    /// Explicit whole source object IDs. Each copy repeats this complete assembly; no selection fallback.
    pub sources: Vec<String>,
    /// Explicit authored brush or terrain faces. Instanced and model surfaces are unsupported.
    pub faces: Vec<SurfaceScatterFaceArgs>,
    /// Additional copies, excluding originals: 1–64, within the generated-object/side limits.
    pub count: u32,
    /// Deterministic random seed. The same admitted source, faces and settings reproduce the poses.
    pub seed: u64,
    /// Align the first stable source's captured local +Z to each sampled surface normal. Defaults to false.
    #[serde(default)]
    pub align_normal: bool,
    /// Ordered minimum/maximum heading in degrees within ±360. Around the sampled normal when aligned, otherwise world Z. Defaults to [0,0].
    #[serde(default)]
    pub heading: [f64; 2],
    /// Ordered positive minimum/maximum uniform scale factors. Defaults to [1,1]. Authored MDL modelscale limits still apply.
    #[serde(default = "scatter_scale")]
    pub scale: [f64; 2],
    /// World-unit offset along the sampled normal, within ±65536. Defaults to zero.
    #[serde(default)]
    pub normal_offset: f64,
    /// Keep textures attached to copied geometry. Defaults to true.
    #[serde(default = "scatter_texture_lock")]
    pub texture_lock: bool,
    /// Point of the source that touches the surface: selection_bottom (stands on it), selection_center, current_transform_pivot or custom_world_point. By default one point source uses its origin and other assemblies their bounds center, which sinks brushes halfway.
    pub pivot_source: Option<crate::session::repeat::PivotSource>,
    /// Source-world point mapped to each sample plus normal offset. Required for custom_world_point.
    pub pivot: Option<[f64; 3]>,
    /// Naming and internal/external reference policies; omitted values retain the array defaults.
    #[serde(default)]
    pub policies: crate::session::repeat::Policies,
    /// get_repeat_array.document_generation recorded when capturing source and face IDs. Map replacement requires recapturing those IDs.
    pub source_generation: u64,
    /// Latest get_repeat_array.snapshot. Invalid/stale requests retain the current draft.
    pub snapshot: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurfaceScatterFaceArgs {
    pub solid: u32,
    pub side: u32,
}

fn scatter_scale() -> [f64; 2] {
    [1.0; 2]
}

fn scatter_texture_lock() -> bool {
    true
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepeatArrayTokenArgs {
    pub token: u64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewLastRepeatArrayArgs {
    /// Latest get_repeat_array.snapshot. Resolves saved intent against the current selection.
    pub snapshot: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewPrefabArgs {
    pub name: String,
    pub snapshot: String,
    /// World position for the source pivot. Defaults to [0,0,0].
    pub position: Option<[f64; 3]>,
    /// World XYZ degrees, applied after scale about the source pivot. Defaults to [0,0,0].
    pub rotation: Option<[f64; 3]>,
    /// Positive XYZ factors, default [1,1,1]. Plain point origins follow XYZ scaling; authored MDL models require uniform factors and supported native modelscale. Static/detail model resizing is unsupported.
    pub scale: Option<[f64; 3]>,
    /// Source-world pivot mapped to position. Defaults to the original authored bounds center.
    pub pivot: Option<[f64; 3]>,
    pub keep_external_links: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurfacePlacementPickArgs {
    pub token: u64,
    pub origin: [f64; 3],
    pub direction: [f64; 3],
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeginSurfacePlacementPickArgs {
    pub ids: Option<Vec<String>>,
    pub method: Option<String>,
    pub source_corner: Option<SurfaceCornerRef>,
    #[serde(default)]
    pub align: bool,
    pub offset: Option<f64>,
    pub texture_lock: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FxWarpArgs {
    /// none, stretch_x, stretch_z, shift_x, shift_y or shift_z.
    pub kind: String,
    /// Zero for none. Stretch factor 1–1.484, or shift by −10 to 10 units.
    pub value: f64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SetViewArgs {
    /// Play or pause Material time in Textured view. Seeking without true pauses at the requested time.
    pub material_playback: Option<bool>,
    /// Shared display policy: legacy or hdr. Entering HDR requires scene_exposure_ev.
    pub scene_display: Option<String>,
    /// Shared finite -8..8 Scene exposure EV; applies only to active HDR panes.
    pub scene_exposure_ev: Option<f64>,
    pub instance_contents: Option<bool>,
    /// Unshadowed authored constant point/spot/direct sun preview; defaults off. One visible sun; optional sky ambient, no bounce/shadows/sky visibility.
    pub lighting_preview: Option<bool>,
    /// Authored source channel: ldr (default) or hdr; independent of sky_channel and build/game channels.
    pub lighting_channel: Option<String>,
    /// Include the admitted sun's selected-channel unshadowed sky ambient; defaults off. No sky visibility or occlusion.
    pub lighting_sky_ambient: Option<bool>,
    /// fast interpolates vertex lighting; detail evaluates fragments (default) and supports normal maps.
    pub lighting_quality: Option<String>,
    /// Editor exposure -8..8 EV (default 0), followed by per-channel Reinhard; no native tone-map claim.
    pub lighting_exposure_ev: Option<f64>,
    /// Material and render FX time in seconds from 0 to 3600. Playback with the Play button is a UI feature; this sets one moment.
    pub material_animation_time: Option<f64>,
    /// Phase for timed render FX. 0 uses each VMF ID. 1..2047 sets one runtime index for all.
    pub fx_entity_index: Option<u16>,
    /// Fade in/out updates since the authored amount, from 0 to 255.
    pub fx_updates: Option<u8>,
    /// Distort and Hologram opacity sample, −32 through 31.
    pub fx_jitter: Option<i8>,
    /// One Distort or Hologram deformation for skeletal props.
    pub fx_warp: Option<FxWarpArgs>,
    /// Explode time since the animation update, 0 through 100 ms.
    pub fx_age_ms: Option<u8>,
    /// Particle preview scope: off, selected or all visible authored entities.
    pub particle_preview: Option<String>,
    /// Particle preview time in seconds, from 0 through 20.
    pub particle_time: Option<f64>,

    /// Preview authored Sprite modes 1–5, 7, 9 and 10. Requires sprite_resources. Glow needs env_sprite and Perspective.
    pub additive_sprite_guides: Option<bool>,
    /// Opt-in flat-brush and world/func_detail terrain normals under fixed editor light or Detail authored-light preview. Defaults off.
    pub normal_maps: Option<bool>,
    /// Stronger fixed ambient/directional sculpt-relief shading in Textured view. Defaults off, preserving ordinary weak shading. Authored-light receivers override it; tools/helpers remain unchanged.
    pub surface_shading: Option<bool>,
    /// Show selected object/face edges and model brackets. Defaults on; selection, picking and tool guides remain active.
    pub selection_outlines: Option<bool>,
    /// Tint selected brush faces and models without changing selection or outlines.
    pub selection_tint: Option<bool>,
    /// Show literal FGD icons. Also sets sprite_resources when that option is omitted, preserving older combined-image requests.
    pub entity_images: Option<bool>,
    /// Show literal FGD studio/studioprop editor meshes; false keeps ordinary boxes.
    pub entity_model_guides: Option<bool>,
    /// Display authored MDL meshes; false retains exact model bounds as wire markers. Picking and diagnostics stay unchanged.
    pub authored_models: Option<bool>,
    /// Display Sprites independently of literal FGD icons. Use additive_sprite_guides for authored appearance.
    pub sprite_resources: Option<bool>,
    /// Display ordinary point/light helpers and FGD sphere/line/projector/frustum guides. Selected outlines and error markers remain.
    pub entity_helpers: Option<bool>,
    /// Display aggregate selected bounds, center and XYZ extents. Exact selected object/face identities stay unchanged.
    pub selection_bounds: Option<bool>,
    /// Draw clip, trigger, nodraw and skybox brushes.
    pub tool_textures: Option<bool>,
    /// Preview the selected world sky on sky surfaces in perspective textured views. Requires all six supported faces of the explicit editor sky channel.
    pub sky_preview: Option<bool>,
    pub sky3d_preview: Option<bool>,
    /// Explicit editor sky channel: ldr (default) or hdr; never selects a game/build channel.
    pub sky_channel: Option<String>,
    /// HDR sky-only exposure in EV, finite -8 through 8; LDR pixels remain unchanged.
    pub sky_exposure_ev: Option<f64>,
    /// Show the explicitly prepared shared rope pose. Use get/set_rope_preview for preparation and playback.
    pub rope_preview: Option<bool>,
    /// Show the current compilation's leak path through geometry.
    pub leak_path: Option<bool>,
    /// textured, flat, wireframe, lightmap_density, or smoothing_groups; works in every projection.
    pub surface: Option<String>,
    /// Same choices, for the editor's top, front and side panes. Starts as wireframe. render_view uses surface.
    pub flat_surface: Option<String>,
    /// Highlight membership in this smoothing/hard-edge group, 1–32.
    pub smoothing_group: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderArgs {
    /// Temporary Scene display policy: legacy or hdr. Entering HDR requires scene_exposure_ev.
    pub scene_display: Option<String>,
    /// Temporary finite -8..8 Scene exposure EV; never changes shared settings.
    pub scene_exposure_ev: Option<f64>,
    /// Optional configured pane index 0–3; uses that camera without activating the pane.
    pub pane: Option<usize>,
    pub instance_contents: Option<bool>,
    /// Unshadowed authored constant point/spot/direct sun preview; defaults off. One visible sun; optional sky ambient, no bounce/shadows/sky visibility.
    pub lighting_preview: Option<bool>,
    /// Authored source channel: ldr (default) or hdr; independent of sky_channel and build/game channels.
    pub lighting_channel: Option<String>,
    /// Include the admitted sun's selected-channel unshadowed sky ambient; defaults off. No sky visibility or occlusion.
    pub lighting_sky_ambient: Option<bool>,
    /// fast interpolates vertex lighting; detail evaluates fragments (default) and supports normal maps.
    pub lighting_quality: Option<String>,
    /// Editor exposure -8..8 EV (default 0), followed by per-channel Reinhard; no native tone-map claim.
    pub lighting_exposure_ev: Option<f64>,
    /// Temporary Material and render FX time in seconds from 0 to 3600. Shared view time is unchanged.
    pub material_animation_time: Option<f64>,
    /// Phase for timed render FX. 0 uses each VMF ID. 1..2047 sets one runtime index for all.
    pub fx_entity_index: Option<u16>,
    /// Fade in/out updates since the authored amount, from 0 to 255.
    pub fx_updates: Option<u8>,
    /// Distort and Hologram opacity sample, −32 through 31.
    pub fx_jitter: Option<i8>,
    /// One Distort or Hologram deformation for skeletal props.
    pub fx_warp: Option<FxWarpArgs>,
    /// Explode time since the animation update, 0 through 100 ms.
    pub fx_age_ms: Option<u8>,
    /// Temporary particle preview scope: off, selected or all.
    pub particle_preview: Option<String>,
    /// Temporary particle time in seconds from 0 through 20.
    pub particle_time: Option<f64>,

    /// Temporary authored Sprite guide override. Leaves literal icons unchanged.
    pub additive_sprite_guides: Option<bool>,
    /// Temporary flat-brush and world/func_detail terrain normal-map preview; never changes shared settings. Textured only; models excluded.
    pub normal_maps: Option<bool>,
    /// Temporary stronger fixed ambient/directional surface shading in Textured view; leaves shared settings unchanged. False preserves ordinary weak shading; authored-light receivers override it.
    pub surface_shading: Option<bool>,
    /// Temporary selected-edge/model-bracket visibility override; leaves shared settings and picking unchanged.
    pub selection_outlines: Option<bool>,
    /// Tint selected brush faces and models without changing selection or outlines.
    pub selection_tint: Option<bool>,
    /// Show literal FGD icons. Also sets sprite_resources when that option is omitted, preserving older combined-image requests.
    pub entity_images: Option<bool>,
    /// Show literal FGD studio/studioprop editor meshes; false keeps ordinary boxes.
    pub entity_model_guides: Option<bool>,
    /// Display authored MDL meshes; false retains exact model bounds as wire markers. Picking and diagnostics stay unchanged.
    pub authored_models: Option<bool>,
    /// Display Sprites independently of literal FGD icons. Use additive_sprite_guides for authored appearance.
    pub sprite_resources: Option<bool>,
    /// Display ordinary point/light helpers and FGD sphere/line/projector/frustum guides. Selected outlines and error markers remain.
    pub entity_helpers: Option<bool>,
    /// Display aggregate selected bounds, center and XYZ extents. Exact selected object/face identities stay unchanged.
    pub selection_bounds: Option<bool>,
    /// Camera overrides; defaults to the user's current view.
    pub camera: Option<CameraSpec>,
    /// Image size in pixels (default 1024x576).
    /// Include static policies and limit catalogues. Default false; statuses and diagnostics are always returned.
    #[serde(default)]
    pub include_details: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Draw tool brushes (nodraw, clip, trigger, skybox). Defaults to the editor setting.
    pub tool_textures: Option<bool>,
    /// Preview the selected world sky on sky surfaces in perspective textured views. Requires all six supported faces of the explicit editor sky channel.
    pub sky_preview: Option<bool>,
    pub sky3d_preview: Option<bool>,
    /// Explicit editor sky channel: ldr (default) or hdr; never selects a game/build channel.
    pub sky_channel: Option<String>,
    /// HDR sky-only exposure in EV, finite -8 through 8; LDR pixels remain unchanged.
    pub sky_exposure_ev: Option<f64>,
    /// Temporary prepared rope visibility override; leaves shared view unchanged.
    pub rope_preview: Option<bool>,
    /// Temporary fog visibility override; leaves shared settings unchanged.
    pub fog_preview: Option<bool>,
    /// Temporary explicit env_fog_controller entity:<id>; forces explicit selection.
    pub fog_controller: Option<String>,
    /// Temporary explicit or prepared environment selection, evaluated at the resolved camera.
    pub fog_selection: Option<crate::session::fog::SelectionMode>,
    /// Temporary fog channel; HDR requires active HDR Scene display where fog color applies.
    pub fog_channel: Option<crate::session::fog::Channel>,
    pub leak_path: Option<bool>,
    /// Optional viewport mode override; does not change the user's view.
    pub surface: Option<String>,
    pub smoothing_group: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PickArgs {
    /// Match render_view's temporary Scene display policy.
    pub scene_display: Option<String>,
    /// Match render_view's temporary Scene exposure EV.
    pub scene_exposure_ev: Option<f64>,
    /// Match render_view.pane; does not activate the pane or publish its camera.
    pub pane: Option<usize>,
    pub instance_contents: Option<bool>,
    /// Match render_view's temporary tool brush visibility. Defaults to the shared view.
    pub tool_textures: Option<bool>,
    /// Match a temporary render_view particle scope for posed models.
    pub particle_preview: Option<String>,
    /// Match a temporary render_view particle seek for posed models.
    pub particle_time: Option<f64>,
    /// Pixel column and row in an image rendered with the same camera and size.
    pub x: f32,
    pub y: f32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub camera: Option<CameraSpec>,
    /// Match a temporary render_view rope_preview override; defaults to the shared view.
    pub rope_preview: Option<bool>,
    /// Match render_view's temporary fog visibility override.
    pub fog_preview: Option<bool>,
    /// Match render_view's temporary explicit controller override.
    pub fog_controller: Option<String>,
    /// Match render_view's temporary fog selection override.
    pub fog_selection: Option<crate::session::fog::SelectionMode>,
    /// Match render_view's temporary fog channel override.
    pub fog_channel: Option<crate::session::fog::Channel>,
    /// Match render_view's temporary viewport mode.
    pub surface: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RaycastArgs {
    pub origin: [f64; 3],
    pub direction: [f64; 3],
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectHitArgs {
    pub origin: [f64; 3],
    pub direction: [f64; 3],
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PrimitiveFrameArgs {
    pub token: String,
    pub aspect: Option<f32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ContextViewArgs {
    pub show_regions: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CameraViewSaveArgs {
    pub name: String,
    pub replace_id: Option<u32>,
    pub generation: Option<u64>,
    pub revision: Option<u64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct CameraViewIdArgs {
    pub id: u32,
    pub generation: Option<u64>,
    pub revision: Option<u64>,
}

pub(in crate::mcp) fn camera_view_guard(
    generation: Option<u64>,
    revision: Option<u64>,
) -> Result<Option<crate::session::saved_views::Guard>, String> {
    match (generation, revision) {
        (None, None) => Ok(None),
        (Some(generation), Some(revision)) => Ok(Some((generation, revision))),
        _ => Err("Supply both generation and revision from get_camera_views".into()),
    }
}

macro_rules! view_update {
    ($($args:ty),+) => { $(
        impl $args {
            pub(in crate::mcp) fn view_update(&self) -> crate::session::ViewUpdate<'_> {
                crate::session::ViewUpdate {
                    scene_display: self.scene_display.as_deref(),
                    scene_exposure_ev: self.scene_exposure_ev,
                    instance_contents: self.instance_contents,
                    lighting_preview: self.lighting_preview,
                    lighting_channel: self.lighting_channel.as_deref(),
                    lighting_sky_ambient: self.lighting_sky_ambient,
                    lighting_quality: self.lighting_quality.as_deref(),
                    lighting_exposure_ev: self.lighting_exposure_ev,
                    material_animation_time: self.material_animation_time,
                    fx_entity_index: self.fx_entity_index,
                    fx_updates: self.fx_updates,
                    fx_jitter: self.fx_jitter,
                    fx_warp: self.fx_warp.as_ref().map(|w| (w.kind.as_str(), w.value)),
                    fx_age_ms: self.fx_age_ms,
                    particle_preview: self.particle_preview.as_deref(),
                    particle_time: self.particle_time,
                    additive_sprite_guides: self.additive_sprite_guides,
                    normal_maps: self.normal_maps,
                    surface_shading: self.surface_shading,
                    surface: self.surface.as_deref(),
                    smoothing_group: self.smoothing_group,
                    tool_textures: self.tool_textures,
                    leak_path: self.leak_path,
                    sky_preview: self.sky_preview,
                    sky3d_preview: self.sky3d_preview,
                    rope_preview: self.rope_preview,
                    selection_outlines: self.selection_outlines,
                    selection_tint: self.selection_tint,
                    entity_images: self.entity_images,
                    entity_model_guides: self.entity_model_guides,
                    authored_models: self.authored_models,
                    sprite_resources: self.sprite_resources,
                    entity_helpers: self.entity_helpers,
                    selection_bounds: self.selection_bounds,
                    sky_channel: self.sky_channel.as_deref(),
                    sky_exposure_ev: self.sky_exposure_ev,
                }
            }
        }
    )+ };
}
view_update!(SetViewArgs, RenderArgs);
