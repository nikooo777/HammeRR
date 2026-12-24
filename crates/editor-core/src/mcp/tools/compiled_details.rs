use super::super::*;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectCompiledDetailsArgs {
    token: Option<String>,
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Prepare,
    Cancel,
    Clear,
    Show,
    Hide,
    Lighting,
    Appearance,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum StyleMode {
    #[default]
    Manual,
    MapStart,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetCompiledDetailsArgs {
    action: Action,
    token: Option<String>,
    background: Option<bool>,
    lighting: Option<String>,
    channel: Option<String>,
    #[schemars(range(min = render::compiled_details::MIN_EXPOSURE_EV, max = render::compiled_details::MAX_EXPOSURE_EV))]
    exposure_ev: Option<f64>,
    modulation_profile: Option<render::compiled_details::ModulationProfile>,
    #[schemars(length(max = 63))]
    style_gains: Option<Vec<render::compiled_details::StyleGain>>,
    style_mode: Option<StyleMode>,
    #[schemars(range(min = 0))]
    style_time_seconds: Option<f64>,
    settled_dynamic_lights: Option<bool>,
    spot_falloff: Option<f32>,
    #[schemars(length(min = 3, max = 4))]
    light_order: Option<Vec<u8>>,
    distance_fade: Option<bool>,
    sway_time_seconds: Option<f32>,
    sway_amplitude: Option<f32>,
    #[schemars(range(min = 0, max = 180))]
    shape_direction_degrees: Option<f32>,
    shape_direction_seed: Option<u32>,
    shape_avoidance: Option<render::compiled_details::ShapeAvoidance>,
}

#[tool_router(router=compiled_details_tools,vis="pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Inspect the explicitly prepared final native detail-prop records from the retained successful BSP without loading assets or initializing graphics. Returns preparation token, native leaf-ordered ordinal/kind/dictionary/model/origin/angles/scale/orientation/sway/shape, exact base RGBExp32 and normalized linear lighting, native style ranges, preview lighting mode and Baked LDR availability/refusal reason, complete layer coverage, separate build freshness and preview observations, explicit loading/prepared/ready/stale/cancelled/unavailable/context_suppressed states and 1–64-row pages. Baked LDR accepts shared base plus stored LDR style 0, rejects ordinary runtime-style extras and keeps its existing 8-bit display. Baked radiance reports exact selected LDR/HDR table availability, per-record shared-base and stored-static provenance, exact style-0 bytes and effective weight, manual gains or authored map-start time, independent exposure and effective/exposed normalized linear colors. Independent static channels use selected stored style 0; legacy shared bases retain their original interpretation. Patterns of the map can include up to four active settled authored points and supported spotlights in compiled entity order. Like the game blending reports pre-lookup linear lighting, native gamma bytes and decoded receiver modulation. The preview uses compiled map-start styles and optional settled lights. No authored source identity is inferred. Nonzero pages require the returned preparation token. Output replacement invalidates retained records. Does not select, pick, edit or frame authored objects."
    )]
    pub(in crate::mcp) fn inspect_compiled_details(
        &self,
        Parameters(args): Parameters<InspectCompiledDetailsArgs>,
    ) -> ToolResult {
        run(|| {
            let token = args.token.as_deref().map(parse_detail_token).transpose()?;
            self.session().inspect_compiled_details(
                token,
                args.offset.unwrap_or(0),
                args.limit.unwrap_or(64),
            )
        })
    }

    #[tool(
        description = "Manage the read-only Compiled details… editor layer through the same Session operations. prepare requires a current successful owned build, retires the previous layer, resets preview lighting to editor_shading and reads exact owned BSP bytes on one cancellable worker; background defaults false. cancel/clear/show/hide/lighting/appearance require the returned preparation token and reject background. Only action lighting accepts lighting: editor_shading, baked_ldr or baked_radiance. Baked radiance requires explicit channel ldr/hdr and exposure_ev -8..8. The default style_mode manual needs style_gains [{style,gain}] with distinct present styles 1..63, finite gains 0..2 and omitted ordinary styles at zero. Manual gives the shared base and stored style 0 unity weight. style_mode map_start requires finite nonnegative style_time_seconds in the native clock range and forbids style_gains. It samples the retained BSP’s initial styles at 10 Hz, applying the authored weights to the base and selected style records. Optional settled_dynamic_lights defaults false and requires map_start. It includes up to four active fixed unnamed style-0 point and spotlight light_dynamic entities in compiled entity order. Spotlights require a native-grid origin and ordered inner and outer angles up to 180 degrees with a positive decoded outer angle. Cones are tested after native quantization. If a detail lies between the cones, supply a positive spot_falloff exponent for the preview. Omit it to require a determinate contribution. Models and scalar details receive the native +X contribution. Fast vertical cards keep their stored lighting. modulation_profile defaults to editor_linear. native_detail requires map_start. Cards require a translucent static UnlitGeneric atlas with vertex color and alpha. Models require Show details first and plain opaque, alpha-tested or translucent static UnlitGeneric materials on body 0 and skin 0. Native detail checks that every light order gives the same gamma bytes unless you specify light_order, a permutation of active lights numbered from 1 in compiled entity order. Both overrides affect only the preview. effective_linear uses the specified order or compiled entity order. Native detail applies the native gamma lookup and receiver shader decode before editor exposure and tone mapping. The full settings update is atomic even before Show or while hidden; invalid or unavailable channels/tables preserve the previous settings. Editor linear combines the shared native base and weighted selected-channel extras, divided by 255. Linear base texture times lighting times 2^EV receives per-channel Reinhard and one editor sRGB conversion. Static provenance is per record; legacy shared bases retain their original interpretation. Zero-count lit records need no table, while nonzero-count records require the selected table. No LDR/HDR substitution. Legacy modes reject channel, exposure and style options. Baked LDR accepts only shared base plus stored LDR style 0 and atomically refuses ordinary runtime styles or missing selected tables, preserving the previous mode. It modulates models and all card forms with that full static contribution / 255, clamped to 0–1 and rounded to 8-bit linear color with editor sRGB output, style 0 fixed at unity and no additional editor directional/authored lights. clear cancels pending work and releases retained geometry; hide preserves preparation and lighting mode. show validates original compiler/output identities and separately observes verified shared model/material assets before atomically enabling the complete set. Missing assets, unsupported material effects and resource limits refuse the whole layer. Full/vertical cards and models face the actual render camera. Plain cards mirror U on even BSP ordinals. Fast upright cards rotate about their bottom center and have no width directly overhead. Other pole views use the Source VectorAngles basis. appearance requires distance_fade, sway_time_seconds 0–60 and sway_amplitude 0–32. In Textured Perspective the optional fade uses the native unzoomed defaults or one compatible compiled env_detail_controller. The controller can limit the default 400-unit width with fademindist and the 1200-unit cutoff with fademaxdist. Appearance reports the effective distance_fade_start and distance_fade_end. Sway affects upper edges. For swaying crosses and tris, choose one: shape_direction_degrees (0 to 180) for a fixed angle or shape_direction_seed (0 to 4294967295) for a repeatable angle per compiled shape. The seed controls the preview only. shape_avoidance optionally replays one synthetic player from start_xy to end_xy over explicit draw updates with radius, force and recovery_per_update. It affects only crosses and tris. Omit it and set amplitude to zero to restore the rest pose. Live I/O, gameplay lighting, runtime player history, live game random directions and native display adaptation are outside the preview. Layer display is suppressed during editing tools/drafts and outside Objects mode. Working region intersects whole compiled-prop geometry bounds, with conservative rotation envelopes for camera-facing cards and models. Temporary authored-ID hiding is independent of this compiler-owned layer; no authored owner is guessed. No authored geometry, selection, picking, camera or Undo changes."
    )]
    pub(in crate::mcp) fn set_compiled_details(
        &self,
        Parameters(args): Parameters<SetCompiledDetailsArgs>,
    ) -> ToolResult {
        run(|| {
            if !matches!(args.action, Action::Lighting)
                && (args.lighting.is_some()
                    || args.channel.is_some()
                    || args.exposure_ev.is_some()
                    || args.modulation_profile.is_some()
                    || args.style_gains.is_some()
                    || args.style_mode.is_some()
                    || args.style_time_seconds.is_some()
                    || args.settled_dynamic_lights.is_some()
                    || args.spot_falloff.is_some()
                    || args.light_order.is_some())
            {
                return Err(
                    "Only the lighting action accepts lighting, channel, exposure, modulation and style options"
                        .into(),
                );
            }
            if !matches!(args.action, Action::Appearance)
                && (args.distance_fade.is_some()
                    || args.sway_time_seconds.is_some()
                    || args.sway_amplitude.is_some()
                    || args.shape_direction_degrees.is_some()
                    || args.shape_direction_seed.is_some()
                    || args.shape_avoidance.is_some())
            {
                return Err(
                    "Only the appearance action accepts distance fade, sway and shape avoidance"
                        .into(),
                );
            }
            match args.action {
                Action::Prepare => {
                    if args.token.is_some() {
                        return Err("Prepare accepts only action and optional background".into());
                    }
                    let request = self.session().begin_compiled_details(Actor::Agent)?;
                    let token = request.token();
                    if args.background.unwrap_or(false) {
                        let shared = self.session.clone();
                        let spawned = std::thread::Builder::new()
                            .name("compiled-details".into())
                            .spawn(self.worker(move || {
                                let prepared = request.run();
                                let _ = ToolSession::lock(&shared)
                                    .finish_compiled_details(Actor::Agent, prepared);
                            }));
                        if let Err(error) = spawned {
                            return self.session().fail_compiled_details(
                                Actor::Agent,
                                token,
                                format!("Could not start compiled detail preparation: {error}"),
                            );
                        }
                        Ok(json!({"status":"loading","token":token.to_string()}))
                    } else {
                        let prepared = request.run();
                        self.session()
                            .finish_compiled_details(Actor::Agent, prepared)
                    }
                }
                action => {
                    if args.background.is_some() {
                        return Err("Only Prepare accepts background".into());
                    }
                    let token = parse_detail_token(
                        args.token
                            .as_deref()
                            .ok_or("Use the returned compiled detail token")?,
                    )?;
                    let mut session = self.session();
                    match action {
                        Action::Cancel => session.cancel_compiled_details(Actor::Agent, token),
                        Action::Clear => session.clear_compiled_details(Actor::Agent, token),
                        Action::Show => {
                            session.set_compiled_details_visible(Actor::Agent, token, true)
                        }
                        Action::Hide => {
                            session.set_compiled_details_visible(Actor::Agent, token, false)
                        }
                        Action::Appearance => session.set_compiled_detail_appearance(
                            Actor::Agent,
                            token,
                            args.distance_fade
                                .ok_or("Appearance requires distance_fade")?,
                            render::compiled_details::SwaySettings {
                                time: args
                                    .sway_time_seconds
                                    .ok_or("Appearance requires sway_time_seconds")?,
                                amplitude: args
                                    .sway_amplitude
                                    .ok_or("Appearance requires sway_amplitude")?,
                                shape_direction_degrees: args.shape_direction_degrees,
                                shape_direction_seed: args.shape_direction_seed,
                                shape_avoidance: args.shape_avoidance,
                            },
                        ),
                        Action::Lighting => {
                            use render::compiled_details::{Lighting, LightingSettings};
                            let mode = Lighting::parse(args.lighting.as_deref().ok_or(
                                "Lighting requires editor_shading, baked_ldr or baked_radiance",
                            )?)?;
                            let (settings, style_time_seconds) = if mode == Lighting::BakedRadiance
                            {
                                let (style_gains, time) = match args.style_mode.unwrap_or_default()
                                {
                                    StyleMode::Manual => {
                                        if args.style_time_seconds.is_some() {
                                            return Err(
                                                "style_time_seconds requires style_mode map_start"
                                                    .into(),
                                            );
                                        }
                                        (
                                            args.style_gains.ok_or(
                                                "Manual detail styles require style_gains",
                                            )?,
                                            None,
                                        )
                                    }
                                    StyleMode::MapStart => {
                                        if args.style_gains.is_some() {
                                            return Err(
                                                "Map-start detail styles cannot use style_gains"
                                                    .into(),
                                            );
                                        }
                                        (Vec::new(), Some(args.style_time_seconds.ok_or("Map-start detail styles require style_time_seconds")?))
                                    }
                                };
                                (
                                    LightingSettings {
                                        mode,
                                        channel: render::LightingChannel::parse(
                                            args.channel
                                                .as_deref()
                                                .ok_or("Baked radiance requires channel")?,
                                        )?,
                                        exposure_ev: args
                                            .exposure_ev
                                            .ok_or("Baked radiance requires exposure_ev")?,
                                        modulation_profile: args
                                            .modulation_profile
                                            .unwrap_or_default(),
                                        style_gains,
                                        spot_falloff: args.spot_falloff,
                                        light_order: args.light_order,
                                        ..Default::default()
                                    },
                                    time,
                                )
                            } else {
                                if args.channel.is_some()
                                    || args.exposure_ev.is_some()
                                    || args.modulation_profile.is_some()
                                    || args.style_gains.is_some()
                                    || args.style_mode.is_some()
                                    || args.style_time_seconds.is_some()
                                    || args.spot_falloff.is_some()
                                    || args.light_order.is_some()
                                {
                                    return Err(
                                        "Channel, exposure, modulation and style options require Baked radiance"
                                            .into(),
                                    );
                                }
                                (
                                    LightingSettings {
                                        mode,
                                        ..Default::default()
                                    },
                                    None,
                                )
                            };
                            if args.settled_dynamic_lights.is_some() && style_time_seconds.is_none()
                            {
                                return Err("settled_dynamic_lights requires Baked radiance and style_mode map_start".into());
                            }
                            session.set_compiled_details_lighting_options(
                                Actor::Agent,
                                token,
                                settings,
                                style_time_seconds,
                                args.settled_dynamic_lights.unwrap_or(false),
                            )
                        }
                        Action::Prepare => unreachable!(),
                    }
                }
            }
        })
    }
}

fn parse_detail_token(raw: &str) -> Result<u64, String> {
    if raw.is_empty()
        || raw.len() > 20
        || raw.starts_with('0')
        || !raw.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err("Detail token must be the returned opaque decimal string".into());
    }
    raw.parse::<u64>()
        .map_err(|_| "Detail token must be the returned opaque decimal string".into())
}
