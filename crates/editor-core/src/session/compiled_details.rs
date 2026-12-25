use std::sync::Arc;

use compiler::{Control, FileIdentity};
use render::{
    Camera, LightingChannel, ResolvedSceneDisplay, SceneMesh, ViewOptions,
    compiled_details::{
        BakedLighting, DistanceFade, Lighting, LightingSettings, MapStartStyles, ModulationProfile,
        SwaySettings,
    },
};
use serde_json::{Value, json};
use source_formats::{
    bsp::{AuthoredLightStyles, Bsp, DetailProp, DetailProps, SettledDetailLights, lump},
    gamefs::asset_relative,
    keyvalues::{FlatBlock, FlatBlockLimits, parse_flat_blocks_controlled},
};

use super::{
    Actor, Session, baked_build,
    worker::{Slot, Ticket},
};

mod assets;
use assets::PreparedAssets;

pub const MAX_ROWS: usize = 64;
pub const MAX_METADATA_BYTES: usize = 32 * 1024 * 1024;
const SOURCE_MODE: baked_build::SourceVerification =
    baked_build::SourceVerification::OriginalMetadata {
        maximum_bytes: MAX_METADATA_BYTES,
    };
const NOTES: &str = "Final native dprp v4 records from the retained successful BSP, including explicit and scattered details; native ordinals have no authored identity. Editor shading is the default preview lighting. Baked LDR adds the shared native base and stored LDR style 0 at editor unity, divides RGBExp32 by 255 as linear modulation, clamps to 0–1 and rounds to 8-bit vertex color, with the editor's sRGB output and no editor lighting. Ordinary runtime styles refuse the complete Baked LDR layer. Cards can apply an authored sway time and amplitude. Swaying crosses and tris need a fixed angle or a seed for repeatable per-shape directions. The seed applies to native record ordinals for this build. Distance fade uses the native unzoomed range in Textured Perspective. One compatible map detail controller can reduce width and cutoff independently. Baked radiance combines the shared base and selected LDR/HDR style records with manual gains or authored map-start patterns. Independent EV preserves linear range until material multiplication and Reinhard display. Static contribution provenance is reported per record; old shared bases keep their original interpretation. Patterns of the map can include up to four settled unnamed points or spotlights for models and scalar details. Set spot_falloff to preview details between spotlight cones. Native fast vertical cards retain their stored lighting. Native detail checks that each record gives the same gamma bytes across orders unless you specify light_order. Spot falloff and order are preview choices. Cross and tri avoidance can sample one synthetic player path. Runtime light mutations, gameplay lighting, the live game random stream and native display adaptation are outside the preview. Even BSP ordinals mirror plain cards. Fast upright cards rotate about the bottom center and collapse when viewed along their vertical axis. Other pole views use the Source VectorAngles basis. Original compiler source guards and separately captured preview asset observations are checked independently. Preview texture reads do not acquire compiler provenance. Preparation verifies exact MDL/VVD/VTX identities in the shared model cache and refreshes requested stable material IDs. Currentness covers the committed map/settings/content epoch and tracked guards, not every world material. Unapplied drafts are not compiled. The layer never participates in authored picking, bounds, selection or Undo.";

struct Pending {
    token: u64,
    build: u64,
    identity: Arc<()>,
    control: Control,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) worker: Slot,
    serial: u64,
    pending: Option<Pending>,
    ready: Option<Ready>,
    requested: bool,
    displayed: bool,
    status: &'static str,
    error: Option<String>,
    lighting: LightingSettings,
    distance_fade: bool,
    sway: SwaySettings,
}

struct Ready {
    build: u64,
    records: DetailProps,
    material: String,
    baked: BakedLighting,
    authored_styles: Result<AuthoredLightStyles, String>,
    settled_detail_lights: Result<Arc<SettledDetailLights>, String>,
    distance_fade: Result<DistanceFade, String>,
    assets: Option<PreparedAssets>,
}

impl Ready {
    fn geometry(&self) -> Option<&SceneMesh> {
        self.assets.as_ref().map(|assets| &assets.mesh)
    }
}

struct Freshness {
    build: Value,
    preview_assets: Value,
    current: bool,
}

pub struct Request {
    token: u64,
    build: u64,
    identity: Arc<()>,
    control: Control,
    output: FileIdentity,
    lighting: compiler::LightingMode,
    worker: Ticket,
}

pub struct Preparation {
    token: u64,
    build: u64,
    identity: Arc<()>,
    control: Control,
    records: Result<Decoded, String>,
    _worker: Ticket,
}

struct Decoded {
    records: DetailProps,
    material: String,
    baked: BakedLighting,
    authored_styles: Result<AuthoredLightStyles, String>,
    settled_detail_lights: Result<Arc<SettledDetailLights>, String>,
    distance_fade: Result<DistanceFade, String>,
}

impl Request {
    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn run(self) -> Preparation {
        let records = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode(&self.output, self.lighting, &self.control)
        }))
        .unwrap_or_else(|_| Err("Compiled detail preparation panicked".into()));
        Preparation {
            token: self.token,
            build: self.build,
            identity: self.identity,
            control: self.control,
            records,
            _worker: self.worker,
        }
    }
}

fn detail_controller_key(key: &str) -> &str {
    let key = key.trim_end_matches(' ');
    key.split_once('#').map_or(key, |(base, _)| base)
}

fn detail_controller_field<'a>(controller: &'a FlatBlock, name: &str) -> Result<&'a str, String> {
    let mut field = None;
    for (key, value) in controller {
        if detail_controller_key(key).eq_ignore_ascii_case(name)
            && (key.len() != name.len()
                || (name == "classname" && key != name)
                || field.replace(value.as_str()).is_some())
        {
            return Err(format!("Detail controller has an ambiguous {name} field"));
        }
    }
    field.ok_or_else(|| format!("Detail controller needs a {name} field"))
}

fn detail_controller_fade(blocks: &[FlatBlock]) -> Result<DistanceFade, String> {
    const CLASSNAME: &str = "env_detail_controller";
    const MAX_NATIVE_TOKEN_BYTES: usize = 2047;
    let mut controllers = blocks.iter().filter(|block| {
        block.iter().any(|(key, value)| {
            detail_controller_key(key).eq_ignore_ascii_case("classname")
                && value.trim_ascii().eq_ignore_ascii_case(CLASSNAME)
        })
    });
    let Some(controller) = controllers.next() else {
        return Ok(DistanceFade::default());
    };
    if controllers.next().is_some() {
        return Err("Distance fade supports at most one compiled detail controller".into());
    }
    if controller.iter().any(|(key, value)| {
        key.len() > MAX_NATIVE_TOKEN_BYTES || value.len() > MAX_NATIVE_TOKEN_BYTES
    }) {
        return Err("Detail controller exceeds the native entity token length".into());
    }
    if !detail_controller_field(controller, "classname")?.eq_ignore_ascii_case(CLASSNAME) {
        return Err("Detail controller needs an unambiguous classname".into());
    }
    let distance = |name| {
        detail_controller_field(controller, name)?
            .trim_ascii()
            .parse::<f64>()
            .map(|value| value as f32)
            .map_err(|_| format!("Detail controller {name} must be a decimal number"))
    };
    DistanceFade::from_controller(distance("fademindist")?, distance("fademaxdist")?)
}

fn decode(
    output: &FileIdentity,
    mode: compiler::LightingMode,
    control: &Control,
) -> Result<Decoded, String> {
    let bytes = baked_build::read_owned_bytes_controlled(output, control)?;
    baked_build::decoded_bsp_bound(&bytes)?;
    control.checkpoint()?;
    let bsp = Bsp::parse(&bytes).map_err(|error| error.to_string())?;
    drop(bytes);
    if bsp.lumps[lump::LEAFS].data.len() > 65_536 * 56 {
        return Err("Detail inspection native leaf data exceeds its 3,670,016-byte bound".into());
    }
    control.checkpoint()?;
    let records = bsp
        .detail_props()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let baked = BakedLighting {
        ldr: bsp
            .detail_prop_lighting(false)
            .map_err(|error| error.to_string())?,
        hdr: bsp
            .detail_prop_lighting(true)
            .map_err(|error| error.to_string())?,
        base_channel: match mode {
            compiler::LightingMode::Fullbright => None,
            compiler::LightingMode::DirectLdr => Some(LightingChannel::Ldr),
            compiler::LightingMode::DirectLdrHdr => Some(LightingChannel::Hdr),
        },
    };
    baked.validate(&records)?;
    let patterns = if baked.base_channel.is_some() {
        AuthoredLightStyles::from_bsp_for_details_controlled(&bsp, &mut || {
            control.checkpoint().map_err(std::io::Error::other)
        })
        .map_err(|error| baked_build::bounded_message(&format!("Map-start detail styles: {error}")))
    } else {
        Err("Map-start detail styles require a lit build".into())
    };
    let (authored_styles, settled_detail_lights) = match patterns {
        Ok((styles, lights)) => (
            Ok(styles),
            lights
                .map(Arc::new)
                .map_err(|error| baked_build::bounded_message(&error.to_string())),
        ),
        Err(error) => (Err(error.clone()), Err(error)),
    };
    let blocks = bsp
        .entities()
        .and_then(|entities| {
            parse_flat_blocks_controlled(
                entities,
                FlatBlockLimits {
                    max_bytes: 1024 * 1024,
                    max_blocks: 8192,
                    max_pairs: 65_536,
                },
                &mut || control.checkpoint().map_err(std::io::Error::other),
            )
        })
        .map_err(|error| baked_build::bounded_message(&error.to_string()));
    let distance_fade = blocks
        .as_deref()
        .map_err(Clone::clone)
        .and_then(detail_controller_fade);
    let material = if records.props.iter().any(|prop| prop.kind != 0) {
        let blocks = blocks?;
        let world = blocks
            .iter()
            .filter(|block| {
                block
                    .iter()
                    .any(|(key, value)| key == "classname" && value == "worldspawn")
            })
            .collect::<Vec<_>>();
        if world.len() != 1 {
            return Err("Compiled details require exactly one native worldspawn".into());
        }
        let entries = world[0]
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("detailmaterial"))
            .collect::<Vec<_>>();
        if entries.len() > 1 {
            return Err("Compiled detail atlas declaration is ambiguous".into());
        }
        let path =
            DetailProps::sprite_material_name(entries.first().map(|(_, value)| value.as_str()));
        if path.len() > 1024 || path.chars().any(char::is_control) {
            return Err("Compiled detail atlas path exceeds its bound".into());
        }
        asset_relative(path).map_err(|error| error.to_string())?
    } else {
        String::new()
    };
    control.checkpoint()?;
    output.verify(control).map_err(|error| error.to_string())?;
    Ok(Decoded {
        records,
        material,
        baked,
        authored_styles,
        settled_detail_lights,
        distance_fade,
    })
}

fn lighting_row(
    ready: &Ready,
    prop: &DetailProp,
    settings: &LightingSettings,
    display: &Result<ResolvedSceneDisplay, String>,
) -> Result<Value, String> {
    let channel = settings.channel;
    let native = (settings.modulation_profile == ModulationProfile::NativeDetail)
        .then(|| ready.baked.native_detail_color(prop, settings))
        .transpose()?;
    let native_base_only = native.is_some_and(|color| color.uses_stored_base_only);
    let static_weight = settings.gain(0);
    let style_zero_policy = if settings.map_start_styles.is_some() {
        "map_start"
    } else {
        "editor_unity"
    };
    let static_color = ready.baked.static_lighting(prop, channel);
    let static_contribution = static_color.as_ref().ok().map(|color| json!({
        "source":color.source,"selected_channel":channel,
        "shared_base_source_channel":if prop.lighting.rgb == [0;3] {None}else{ready.baked.base_channel},
        "style_zero":color.style_zero.map(|color|json!({"rgb":color.rgb,"exponent":color.exponent,"linear":render::compiled_details::baked_ldr_linear(color),"weight":if native_base_only {0.0}else{static_weight}})),
        "linear":if native_base_only {render::compiled_details::baked_ldr_linear(prop.lighting)}else{color.linear.map(|value|value*static_weight)},"style_zero_policy":if native_base_only {"stored_base_only"}else{style_zero_policy}
    }));
    let effective = match settings.mode {
        Lighting::EditorShading => None,
        Lighting::BakedLdr => Some(static_color.as_ref().map_err(Clone::clone)?.linear),
        Lighting::BakedRadiance => Some(match native {
            Some(color) => color.linear.map(f64::from),
            None => ready.baked.linear(prop, settings)?,
        }),
    };
    let exposure_ev = display.as_ref().ok().map(|display| {
        if display.active {
            f64::from(display.effective_exposure_ev(settings.exposure_ev as f32))
        } else {
            settings.exposure_ev
        }
    });
    let vertex_color = if settings.mode == Lighting::BakedLdr {
        effective.map(|color| color.map(|value| (value.clamp(0.0, 1.0) * 255.0).round() as u8))
    } else {
        None
    };
    let exposed = if settings.mode == Lighting::BakedRadiance {
        native
            .map(|color| color.modulation.map(f64::from))
            .or(effective)
            .zip(exposure_ev)
            .map(|(color, ev)| color.map(|value| value * 2.0f64.powf(ev)))
    } else if display.as_ref().is_ok_and(|display| display.active) {
        vertex_color
            .zip(exposure_ev)
            .map(|(color, ev)| color.map(|value| f64::from(value) / 255.0 * 2.0f64.powf(ev)))
    } else {
        None
    };
    let extras = ready.baked.extras(prop, channel).ok().map(|entries| entries.iter().map(|entry| json!({
        "style":entry.style,"rgb":entry.lighting.rgb,"exponent":entry.lighting.exponent,
        "linear":render::compiled_details::baked_ldr_linear(entry.lighting),"gain":settings.gain(entry.style),
        "effective_weight":if native_base_only || settings.mode == Lighting::EditorShading {0.0}else{settings.gain(entry.style)},
        "role":if entry.style == 0 {"static"}else{"runtime_style"}
    })).collect::<Vec<_>>());
    Ok(json!({
        "rgb":prop.lighting.rgb,"exponent":prop.lighting.exponent,"linear":render::compiled_details::baked_ldr_linear(prop.lighting),
        "static_contribution":static_contribution,"selected_table_unavailable_reason":static_color.err(),
        "effective_linear":effective,"exposed_linear":exposed,"requested_exposure_ev":settings.exposure_ev,"effective_exposure_ev":exposure_ev,"exposure_error":display.as_ref().err(),
        "native_gamma_bytes":native.map(|color| color.bytes),
        "native_linear_modulation":native.map(|color| color.modulation),
        "native_stored_base_only":native.map(|color| color.uses_stored_base_only),
        "hdr_active":display.as_ref().is_ok_and(|display|display.active),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else if settings.mode == Lighting::BakedRadiance {"compiled_details"}else{"none"}),
        "vertex_color":vertex_color,
        "style_extras":extras
    }))
}

impl Session {
    pub fn begin_compiled_details(&mut self, actor: Actor) -> Result<Request, String> {
        self.ensure_not_closing()?;
        if self.compiled_details.worker.busy() {
            return Err("Wait for the compiled detail worker to finish".into());
        }
        let control = Control::default();
        let state = baked_build::build_state_controlled(self, SOURCE_MODE, &control)?;
        if state["current"] != true {
            return Err("Compiled detail preparation requires a current successful owned build; compile again".into());
        }
        let build = self
            .compiled
            .as_ref()
            .ok_or("Compile the map before preparing final details")?;
        let output = build
            .lightmap_identity
            .output
            .as_ref()
            .map_err(|error| baked_build::bounded_message(error))?
            .clone();
        let lighting = build.options.lighting;
        let build = build.lightmap_identity.token;
        let worker = self
            .compiled_details
            .worker
            .begin()
            .ok_or("Compiled detail worker is busy")?;
        self.compiled_details.serial = self.compiled_details.serial.wrapping_add(1);
        let token = self.compiled_details.serial;
        let identity = Arc::new(());
        self.compiled_details.ready = None;
        self.compiled_details.requested = false;
        self.compiled_details.status = "loading";
        self.compiled_details.error = None;
        self.compiled_details.displayed = false;
        self.compiled_details.lighting = LightingSettings::default();
        self.compiled_details.distance_fade = false;
        self.compiled_details.sway = SwaySettings::default();
        self.compiled_details.pending = Some(Pending {
            token,
            build,
            identity: identity.clone(),
            control: control.clone(),
        });
        self.drawing.scene += 1;
        self.log(actor, "Prepare compiled details");
        Ok(Request {
            token,
            build,
            identity,
            control,
            output,
            lighting,
            worker,
        })
    }

    pub fn finish_compiled_details(
        &mut self,
        actor: Actor,
        prepared: Preparation,
    ) -> Result<Value, String> {
        let matches = self
            .compiled_details
            .pending
            .as_ref()
            .is_some_and(|pending| {
                pending.token == prepared.token
                    && pending.build == prepared.build
                    && Arc::ptr_eq(&pending.identity, &prepared.identity)
            });
        if !matches {
            return Err("Compiled detail result belongs to an expired request".into());
        }
        self.compiled_details.pending = None;
        let current = self
            .compiled
            .as_ref()
            .is_some_and(|build| build.lightmap_identity.token == prepared.build)
            && baked_build::build_state_controlled(self, SOURCE_MODE, &Control::default())
                .is_ok_and(|state| state["current"] == true);
        if prepared.control.cancelled() && self.compiled_details.status == "cancelling" {
            self.compiled_details.status = "cancelled";
            self.compiled_details.error = Some("Compiled detail preparation cancelled".into());
        } else if prepared.control.cancelled() || self.closing || !current {
            self.compiled_details.status = "stale";
            self.compiled_details.error =
                Some("The owned build or its sources changed during detail preparation".into());
        } else {
            match prepared.records {
                Ok(decoded) => {
                    self.compiled_details.status = "prepared";
                    self.compiled_details.ready = Some(Ready {
                        build: prepared.build,
                        records: decoded.records,
                        material: decoded.material,
                        baked: decoded.baked,
                        authored_styles: decoded.authored_styles,
                        settled_detail_lights: decoded.settled_detail_lights,
                        distance_fade: decoded.distance_fade,
                        assets: None,
                    });
                    self.compiled_details.error = None;
                }
                Err(error) => {
                    self.compiled_details.status = "unavailable";
                    self.compiled_details.error = Some(baked_build::bounded_message(&error));
                }
            }
        }
        self.drawing.scene += 1;
        self.log(
            actor,
            format!("Compiled details {}", self.compiled_details.status),
        );
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub fn fail_compiled_details(
        &mut self,
        actor: Actor,
        token: u64,
        message: String,
    ) -> Result<Value, String> {
        self.check_detail_token(token)?;
        if let Some(pending) = self.compiled_details.pending.take() {
            let _ = pending.control.cancel();
        }
        self.compiled_details.status = "unavailable";
        self.compiled_details.error = Some(baked_build::bounded_message(&message));
        self.drawing.scene += 1;
        self.log(actor, "Compiled detail worker could not start");
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    fn detail_token(&self) -> Option<String> {
        (self.compiled_details.serial != 0
            && !self.compiled_details.status.is_empty()
            && self.compiled_details.status != "not_loaded")
            .then(|| self.compiled_details.serial.to_string())
    }

    fn check_detail_token(&self, token: u64) -> Result<(), String> {
        if token != self.compiled_details.serial || self.detail_token().is_none() {
            return Err("Compiled detail token is expired; inspect again".into());
        }
        Ok(())
    }

    pub fn cancel_compiled_details(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.check_detail_token(token)?;
        let pending = self
            .compiled_details
            .pending
            .as_ref()
            .ok_or("No compiled detail preparation is active")?;
        pending.control.cancel()?;
        self.compiled_details.status = "cancelling";
        self.log(actor, "Cancel compiled detail preparation");
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub fn clear_compiled_details(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.check_detail_token(token)?;
        self.reset_compiled_details();
        self.log(actor, "Clear compiled details");
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub(super) fn reset_compiled_details(&mut self) {
        if let Some(pending) = self.compiled_details.pending.take() {
            let _ = pending.control.cancel();
        }
        self.compiled_details.ready = None;
        self.compiled_details.requested = false;
        self.compiled_details.displayed = false;
        self.compiled_details.status = "not_loaded";
        self.compiled_details.error = None;
        self.compiled_details.lighting = LightingSettings::default();
        self.compiled_details.distance_fade = false;
        self.compiled_details.sway = SwaySettings::default();
        self.compiled_details.serial = self.compiled_details.serial.wrapping_add(1);
        self.drawing.scene += 1;
    }

    fn detail_context_ready(&self) -> bool {
        self.detail_suppression_reason().is_none()
    }

    fn detail_suppression_reason(&self) -> Option<&'static str> {
        if self.working_region_query_active() {
            return Some(
                "Clear the working-region query filter to show compiled details; final native props have no authored object identity",
            );
        }
        if self.face_mode
            || self.viewport_pick_conflict()
            || self.measurement_picking()
            || self.linked_path_picking()
            || self.paint_enabled()
            || !self.component_selection().is_empty()
            || !std::ptr::eq(self.render_document(), self.document())
            || self.block_preview.is_some()
        {
            return Some(
                "Use Objects mode and finish editing tools/drafts to show the compiled detail layer",
            );
        }
        None
    }

    fn detail_current(&self, control: &Control) -> Result<Freshness, String> {
        let mut build = baked_build::build_state_controlled(self, SOURCE_MODE, control)?;
        if self.compiled.is_none() {
            build["diagnostics"] = json!([
                "Compile the map successfully in this session before preparing final details"
            ]);
        }
        let mut preview_assets =
            json!({"status":"not_observed", "compiler_provenance":false,"diagnostics":[]});
        if let Some(ready) = &self.compiled_details.ready {
            if self
                .compiled
                .as_ref()
                .is_none_or(|build| build.lightmap_identity.token != ready.build)
            {
                build["current"] = json!(false);
                build["status"] = json!("unavailable");
            }
            if let Some(assets) = &ready.assets {
                match assets
                    .guard
                    .verify_original_metadata(control, MAX_METADATA_BYTES)
                {
                    Ok(()) => preview_assets["status"] = json!("current"),
                    Err(error) => {
                        preview_assets["status"] = json!("stale");
                        preview_assets["diagnostics"] = json!([baked_build::bounded_message(
                            &format!("Preview asset observations changed: {error}")
                        )]);
                    }
                }
            }
        }
        let current = build["current"] == true && preview_assets["status"] != "stale";
        Ok(Freshness {
            build,
            preview_assets,
            current,
        })
    }

    pub fn compiled_details_observation(&self) -> Value {
        let lights = self
            .compiled_details
            .ready
            .as_ref()
            .and_then(|ready| ready.settled_detail_lights.as_deref().ok());
        json!({"build":self.compiled_world_light_observation(),"token":self.detail_token(),
            "status":if self.compiled_details.requested && self.compiled_details.ready.as_ref().is_some_and(|ready|ready.assets.is_some()) && !self.detail_context_ready(){"context_suppressed"}else if self.compiled_details.status.is_empty(){"not_loaded"}else{self.compiled_details.status},
            "worker_active":self.compiled_details.worker.busy(),"requested":self.compiled_details.requested,
            "displayed":self.compiled_details.displayed && self.detail_context_ready(),"error":self.compiled_details.error,
            "lighting":self.compiled_details.lighting.mode.name(),"lighting_options":self.compiled_details.lighting,
            "settled_dynamic_lights":self.compiled_details.lighting.settled_dynamic_lights(),
            "settled_light_count":lights.map(SettledDetailLights::source_count),
            "has_spot_transition":lights.map(SettledDetailLights::has_spot_transition),
            "settled_dynamic_lights_unavailable_reason":self.compiled_details.ready.as_ref().and_then(|ready|ready.settled_detail_lights.as_ref().err()),
            "appearance":self.compiled_detail_appearance(),
            "complete":self.compiled_details.ready.as_ref().is_some_and(|ready|ready.assets.is_some()),
            "context_ready":self.detail_context_ready(),"suppression_reason":self.detail_suppression_reason(),"working_region":self.working_region_configuration(),"total":self.compiled_details.ready.as_ref().map(|ready|ready.records.props.len())})
    }

    fn compiled_detail_appearance(&self) -> Value {
        let layer = &self.compiled_details;
        let fade = layer.ready.as_ref().map(|ready| &ready.distance_fade);
        let distances = fade
            .and_then(|fade| fade.as_ref().ok())
            .map(|fade| fade.distances());
        json!({"distance_fade":layer.distance_fade,
            "distance_fade_start":distances.map(|[start, _]| start),
            "distance_fade_end":distances.map(|[_, end]| end),
            "distance_fade_unavailable_reason":fade.and_then(|fade|fade.as_ref().err()),
            "sway_time_seconds":layer.sway.time,"sway_amplitude":layer.sway.amplitude,
            "shape_direction_degrees":layer.sway.shape_direction_degrees,
            "shape_direction_seed":layer.sway.shape_direction_seed,
            "shape_avoidance":layer.sway.shape_avoidance})
    }

    pub fn compiled_details_lighting_report(&self) -> Value {
        let view = self.view();
        let camera = self.camera();
        let display = self.resolve_scene_display_for_render(view, &camera);
        let mut report = self.compiled_details_lighting_report_for_display(view, camera, display);
        report["active_pane"] = json!(self.active_view_pane());
        report["panes"] = json!(self.visible_view_panes().iter().map(|pane| {
            let display = self.resolve_scene_display_for_render(view, &pane.camera);
            let settings = &self.compiled_details.lighting;
            json!({"index":pane.index,"active":pane.index==self.active_view_pane(),"projection":pane.camera.projection.name(),"effective_exposure_ev":display.as_ref().ok().map(|display|if display.active {f64::from(display.effective_exposure_ev(settings.exposure_ev as f32))}else{settings.exposure_ev}),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else if settings.mode==Lighting::BakedRadiance {"compiled_details"}else{"none"}),"display_curve":display.as_ref().ok().map(|display|if display.active || settings.mode==Lighting::BakedRadiance {"reinhard_per_channel"}else{"none"}),"hdr_active":display.as_ref().is_ok_and(|display|display.active),"error":display.as_ref().err()})
        }).collect::<Vec<_>>());
        report
    }

    pub fn compiled_details_lighting_report_for_render(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: ResolvedSceneDisplay,
    ) -> Value {
        self.compiled_details_lighting_report_for_display(view, camera, Ok(display))
    }

    fn compiled_details_lighting_report_for_display(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: Result<ResolvedSceneDisplay, String>,
    ) -> Value {
        let ready = self.compiled_details.ready.as_ref();
        let settings = &self.compiled_details.lighting;
        let channels = ready.map(|ready| [LightingChannel::Ldr, LightingChannel::Hdr].map(|channel| {
            let issue = ready.baked.channel_issue(&ready.records, channel);
            json!({"channel":channel,"available":issue.is_none(),"extra_table_present":ready.baked.table(channel).is_some(),"extra_records":ready.baked.table(channel).map(|table|table.len()),"unavailable_reason":issue})
        }));
        let radiance_issue =
            ready.and_then(|ready| ready.baked.channel_issue(&ready.records, settings.channel));
        let channel_static =
            ready.is_some_and(|ready| ready.baked.has_channel_static(&ready.records));
        let style_time_seconds = settings
            .map_start_styles
            .as_ref()
            .map(MapStartStyles::time_seconds);
        let lights = ready.and_then(|ready| ready.settled_detail_lights.as_deref().ok());
        json!({
            "mode":settings.mode.name(),"channel":settings.channel,"exposure_ev":settings.exposure_ev,"style_gains":settings.style_gains,
            "modulation_profile":settings.modulation_profile,
            "style_mode":if style_time_seconds.is_some() {"map_start"}else{"manual"},"style_time_seconds":style_time_seconds,
            "map_start_available":ready.map(|ready|ready.authored_styles.is_ok()),
            "map_start_unavailable_reason":ready.and_then(|ready|ready.authored_styles.as_ref().err()),
            "settled_dynamic_lights":settings.settled_dynamic_lights(),
            "settled_light_count":lights.map(SettledDetailLights::source_count),
            "has_spot_transition":lights.map(SettledDetailLights::has_spot_transition),
            "spot_falloff":settings.spot_falloff,"light_order":settings.light_order,
            "settled_dynamic_lights_available":ready.map(|ready|ready.settled_detail_lights.is_ok()),
            "settled_dynamic_lights_unavailable_reason":ready.and_then(|ready|ready.settled_detail_lights.as_ref().err()),
            "requested_channel":settings.channel,"effective_channel":match settings.mode {Lighting::BakedRadiance if ready.is_some() && radiance_issue.is_none()=>Some(settings.channel), Lighting::BakedLdr if ready.is_some_and(|ready|ready.baked.baked_ldr_issue(&ready.records).is_none())=>Some(LightingChannel::Ldr), _=>None},
            "requested_exposure_ev":settings.exposure_ev,"effective_exposure_ev":display.as_ref().ok().map(|display|if display.active {f64::from(display.effective_exposure_ev(settings.exposure_ev as f32))}else{settings.exposure_ev}),
            "hdr_active":display.as_ref().is_ok_and(|display|display.active),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else if settings.mode == Lighting::BakedRadiance {"compiled_details"}else{"none"}),
            "display_curve":display.as_ref().ok().map(|display|if display.active || settings.mode == Lighting::BakedRadiance {"reinhard_per_channel"}else{"none"}),"exposure_error":display.as_ref().err(),"projection":camera.projection.name(),"surface_view":view.surface.name(),
            "baked_ldr_available":ready.map(|ready|ready.baked.baked_ldr_issue(&ready.records).is_none()),
            "unavailable_reason":ready.and_then(|ready|ready.baked.baked_ldr_issue(&ready.records)),
            "radiance_available":ready.map(|_|radiance_issue.is_none()),"radiance_unavailable_reason":radiance_issue,
            "available_styles":ready.map(|ready|ready.baked.available_styles(&ready.records)),
            "base_source_channel":ready.filter(|_|!channel_static).and_then(|ready|ready.baked.base_channel),
            "base_policy":if channel_static {"per_record_static_contributions"}else{"shared_native_base"},
            "style_zero_policy":if style_time_seconds.is_some() {"map_start"}else{"editor_unity"},
            "channels":channels,"ldr_style_records":ready.and_then(|ready|ready.baked.ldr.as_ref().map(Vec::len)),
            "hdr_style_records":ready.and_then(|ready|ready.baked.hdr.as_ref().map(Vec::len)),
            "display_policy":if settings.modulation_profile == ModulationProfile::NativeDetail {"Native gamma bytes decode through the qualified card or model path to linear modulation before editor exposure and one Reinhard display pass."}else if display.as_ref().is_ok_and(|display|display.active) {"The selected detail representation remains linear through scene composition, then receives shared scene exposure and one Reinhard display pass. Baked LDR retains its bounded rounded vertex representation; Baked radiance retains selected-channel unexposed source radiance. No native appearance or adaptation parity"}else{match settings.mode {
                Lighting::EditorShading => "ordinary editor material and directional shading; stored baked colors and style extras are not applied",
                Lighting::BakedLdr => "shared native base plus stored LDR style 0 at editor unity, linear RGB / 255; clamp 0–1; round to 8-bit; editor sRGB output; no editor lighting; native gamma parity unqualified",
                Lighting::BakedRadiance if style_time_seconds.is_some() => "Authored 10 Hz map-start patterns weight the shared base and selected-channel extras. The editor divides stored RGB by 255 and modulates the linear base texture. Legacy display applies 2^EV, per-channel Reinhard and sRGB output.",
                Lighting::BakedRadiance => "shared native base plus selected-channel stored style 0 at editor unity, then ordinary stored style extras times explicit gain; RGB / 255; omitted ordinary gains zero; linear base texture times lighting times 2^EV, per-channel Reinhard, one editor sRGB output; native gamma parity unqualified",
            }}
        })
    }

    pub fn preflight_compiled_details(&mut self) {
        if self.compiled_details.pending.is_none() && !self.compiled_details.requested {
            return;
        }
        self.preflight_compiled_details_ownership();
    }

    fn preflight_compiled_details_ownership(&mut self) {
        if self.compiled_details.pending.is_none() && self.compiled_details.ready.is_none() {
            return;
        }
        let state = self.detail_current(&Control::default());
        let current = state.as_ref().is_ok_and(|state| state.current);
        if !current && let Some(pending) = &self.compiled_details.pending {
            let _ = pending.control.cancel();
        }
        if state
            .as_ref()
            .is_ok_and(|state| state.build["status"] == "unavailable")
        {
            self.compiled_details.ready = None;
            self.compiled_details.status = "unavailable";
            self.compiled_details.error = Some(
                "Compiled output changed or is no longer owned; prepare again after compiling"
                    .into(),
            );
        }
        let displayed = current
            && self.detail_context_ready()
            && self.compiled_details.requested
            && self
                .compiled_details
                .ready
                .as_ref()
                .is_some_and(|ready| ready.assets.is_some());
        if displayed != self.compiled_details.displayed {
            self.compiled_details.displayed = displayed;
            self.drawing.scene += 1;
        }
    }

    pub fn inspect_compiled_details(
        &mut self,
        token: Option<u64>,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        if !(1..=MAX_ROWS).contains(&limit) || offset.checked_add(limit).is_none() {
            return Err("Compiled detail page must have 1–64 rows without overflow".into());
        }
        if let Some(token) = token {
            self.check_detail_token(token)?;
        } else if offset != 0 {
            return Err("Retained detail pages require the returned preparation token".into());
        }
        self.preflight_compiled_details_ownership();
        let display = self.resolve_scene_display_for_render(self.view(), &self.camera());
        let state = self.detail_current(&Control::default())?;
        let ready = self.compiled_details.ready.as_ref();
        let lighting_rows = ready
            .map(|ready| {
                ready
                    .records
                    .props
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .map(|prop| {
                        lighting_row(ready, prop, &self.compiled_details.lighting, &display)
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let total = ready.map(|ready| ready.records.props.len());
        if total.is_some_and(|total| offset > total) || total.is_none() && offset != 0 {
            return Err("Compiled detail page offset exceeds its retained table".into());
        }
        let rows = ready.map(|ready| ready.records.props.iter().enumerate().skip(offset).take(limit).map(|(ordinal,prop)| json!({
            "ordinal":ordinal,"kind":prop.kind,"kind_name":match prop.kind {0=>"model",1=>"card",2=>"cross",3=>"tri",_=>"unknown"},
            "dictionary_index":prop.model,"model":if prop.kind == 0 {ready.records.model_name(usize::from(prop.model)).ok()} else {None},
            "leaf":prop.leaf,"origin":prop.origin,"angles":prop.angles,"scale":if prop.kind == 0 {1.0} else {prop.scale},
            "orientation":prop.orientation,"sway":prop.sway,"shape_angle":prop.shape_angle,"shape_size":prop.shape_size,
            "lighting":lighting_rows.as_ref().map(|rows|&rows[ordinal-offset]),"light_styles":prop.light_styles,"light_style_count":prop.light_style_count,
            "source_association":null,
            "bounds":ready.geometry().and_then(|mesh|mesh.detail_parts.iter().find(|part|part.ordinal==ordinal)).map(|part|part.bounds.map(|point|point.to_array())),
            "in_working_region":ready.geometry().and_then(|mesh|mesh.detail_parts.iter().find(|part|part.ordinal==ordinal)).map(|part|self.working_region_bounds_visible(Some(part.bounds))),
            "bounds_policy":if matches!(prop.kind, 0 | 1) && prop.orientation!=0 {"conservative_camera_rotation_envelope"}else{"posed_geometry"}
        })).collect::<Vec<_>>()).unwrap_or_default();
        let status = if ready.is_some() && !state.current {
            "stale"
        } else if self.compiled_details.requested
            && ready.is_some_and(|ready| ready.assets.is_some())
            && !self.detail_context_ready()
        {
            "context_suppressed"
        } else if self.compiled_details.status.is_empty() {
            "not_loaded"
        } else {
            self.compiled_details.status
        };
        let mut report = json!({"status":status,"token":self.detail_token(),
            "build":state.build,"preview_assets":state.preview_assets,"current":state.current,"requested":self.compiled_details.requested,"displayed":self.compiled_details.displayed,"worker_active":self.compiled_details.worker.busy(),
            "complete":ready.is_some_and(|ready|ready.assets.is_some()),"error":self.compiled_details.error,
            "lighting":self.compiled_details_lighting_report(),"appearance":self.compiled_detail_appearance(),
            "suppression_reason":self.detail_suppression_reason(),"working_region":self.working_region_summary(),
            "page":{"offset":offset,"limit":limit,"total":total,"returned":rows.len(),"next_offset":total.filter(|total|offset+rows.len()<*total).map(|_|offset+rows.len()),"rows":rows},
            "sprite_material":ready.map(|ready|ready.material.as_str()),"counts":ready.map(|ready|{
                let mut counts=[0usize;4]; for prop in &ready.records.props { counts[usize::from(prop.kind)]+=1; }
                json!({"models":counts[0],"cards":counts[1],"cross":counts[2],"tri":counts[3]})}),
            "geometry":ready.and_then(Ready::geometry).map(|mesh|json!({"vertices":mesh.vertices.len(),"indices":mesh.indices.len(),"wire_vertices":mesh.wire_lines.len()+mesh.detail_billboards.len()*8,"billboard_cards":mesh.detail_billboards.len(),"retained_bytes":mesh.compiled_detail_bytes()})),
            "preview_resources_bytes":ready.map(|ready|ready.assets.as_ref().map_or(0, |assets| assets.bytes)),"notes":NOTES,
            "view_policy":{"working_region":"whole_compiled_prop_bounds with draw distance and the effective camera-following box; camera-facing models and cards use a conservative rotation envelope","authored_editor_hiding":"independent; native records have no authored owner","authored_query_filter":"suppresses_layer_without_authored_object_identity","eligible_records":ready.and_then(Ready::geometry).map(|mesh|mesh.detail_parts.len()),"region_records":ready.and_then(Ready::geometry).map(|mesh|mesh.detail_parts.iter().filter(|part|self.working_region_bounds_visible(Some(part.bounds))).count())},
            "limits":{"bsp_bytes":baked_build::MAX_BSP_BYTES,"decoded_bsp_bytes":baked_build::MAX_BSP_BYTES,"rows":MAX_ROWS,"props":source_formats::bsp::MAX_DETAIL_PROPS,"geometry_bytes":render::compiled_details::MAX_BYTES,"preview_source_bytes":assets::MAX_ASSET_BYTES,"model_asset_bytes":assets::MAX_ASSET_BYTES,"texture_payload_bytes":assets::MAX_ASSET_BYTES,"metadata_bytes":MAX_METADATA_BYTES,"active_workers":1}});
        let observed = self.detail_current(&Control::default())?;
        if observed.build["status"] == "unavailable" {
            self.preflight_compiled_details_ownership();
            report["status"] = json!(if self.compiled_details.status.is_empty()
                || self.compiled_details.status == "not_loaded"
            {
                "not_loaded"
            } else {
                "unavailable"
            });
            report["view_policy"]["eligible_records"] = Value::Null;
            report["view_policy"]["region_records"] = Value::Null;
            report["complete"] = json!(false);
            report["displayed"] = json!(false);
            report["lighting"]["baked_ldr_available"] = Value::Null;
            report["lighting"]["unavailable_reason"] = Value::Null;
            report["lighting"]["ldr_style_records"] = Value::Null;
            for field in [
                "hdr_style_records",
                "base_source_channel",
                "base_policy",
                "available_styles",
                "channels",
                "radiance_available",
                "radiance_unavailable_reason",
                "map_start_available",
                "map_start_unavailable_reason",
                "settled_dynamic_lights_available",
                "settled_light_count",
                "has_spot_transition",
                "settled_dynamic_lights_unavailable_reason",
            ] {
                report["lighting"][field] = Value::Null;
            }
            report["page"] = json!({"offset":offset,"limit":limit,"total":null,"returned":0,"next_offset":null,"rows":[]});
            for field in [
                "counts",
                "geometry",
                "sprite_material",
                "preview_resources_bytes",
            ] {
                report[field] = Value::Null;
            }
        } else if !observed.current && self.compiled_details.ready.is_some() {
            if self.compiled_details.displayed {
                self.compiled_details.displayed = false;
                self.drawing.scene += 1;
            }
            report["status"] = json!("stale");
            report["displayed"] = json!(false);
        }
        report["build"] = observed.build;
        report["preview_assets"] = observed.preview_assets;
        report["current"] = json!(observed.current);
        Ok(report)
    }

    pub fn set_compiled_details_visible(
        &mut self,
        actor: Actor,
        token: u64,
        visible: bool,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_detail_token(token)?;
        if !visible {
            self.compiled_details.requested = false;
            self.compiled_details.displayed = false;
            self.drawing.scene += 1;
            return self.inspect_compiled_details(None, 0, MAX_ROWS);
        }
        self.inspection_viewport_ready("showing compiled details")?;
        if let Some(reason) = self.detail_suppression_reason() {
            return Err(reason.into());
        }
        let control = Control::default();
        if !self.detail_current(&control)?.current {
            return Err("Show compiled details requires the current owned build and unchanged preview assets".into());
        }
        let mut ready = self
            .compiled_details
            .ready
            .take()
            .ok_or("Prepare compiled details first")?;
        let result = (|| {
            let build = self
                .compiled
                .as_ref()
                .ok_or("The successful build is no longer retained")?;
            let output = build
                .lightmap_identity
                .output
                .as_ref()
                .map_err(Clone::clone)?;
            output.verify(&control).map_err(|error| error.to_string())?;
            if ready.assets.is_none() {
                let mut assets =
                    self.prepare_detail_assets(&ready.records, &ready.material, &control)?;
                if self.compiled_details.lighting.modulation_profile
                    == ModulationProfile::NativeDetail
                {
                    assets.native_modulation.as_ref().map_err(Clone::clone)?;
                }
                assets.mesh.set_compiled_detail_lighting_options(
                    &ready.records,
                    &ready.baked,
                    &self.compiled_details.lighting,
                )?;
                if self.compiled_details.distance_fade {
                    assets.mesh.validate_compiled_detail_fade(&ready.records)?;
                }
                if self.compiled_details.sway.active() {
                    assets
                        .mesh
                        .set_compiled_detail_sway(&ready.records, self.compiled_details.sway)?;
                }
                ready.assets = Some(assets);
            }
            let build = self
                .compiled
                .as_ref()
                .ok_or("The successful build is no longer retained")?;
            if let Some(error) = baked_build::source_issue_with_mode(build, SOURCE_MODE, &control) {
                return Err(error);
            }
            build
                .lightmap_identity
                .output
                .as_ref()
                .map_err(Clone::clone)?
                .verify(&control)
                .map_err(|error| error.to_string())?;
            if let Some(assets) = &ready.assets {
                assets
                    .guard
                    .verify_original_metadata(&control, MAX_METADATA_BYTES)
                    .map_err(|error| error.to_string())?;
            }
            control.checkpoint()
        })();
        self.compiled_details.ready = Some(ready);
        if let Err(error) = result {
            self.compiled_details.requested = false;
            self.compiled_details.displayed = false;
            self.compiled_details.status = "unavailable";
            self.compiled_details.error = Some(baked_build::bounded_message(&error));
            if let Some(ready) = &mut self.compiled_details.ready {
                ready.assets = None;
            }
            self.drawing.scene += 1;
            return Err(error);
        }
        self.compiled_details.requested = true;
        self.compiled_details.displayed = true;
        self.compiled_details.status = "ready";
        self.compiled_details.error = None;
        self.drawing.scene += 1;
        self.log(actor, "Show compiled details");
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub fn set_compiled_detail_appearance(
        &mut self,
        actor: Actor,
        token: u64,
        distance_fade: bool,
        sway: SwaySettings,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_detail_token(token)?;
        if self.compiled_details.worker.busy() {
            return Err("Wait for the compiled detail worker before applying appearance".into());
        }
        let control = Control::default();
        if !self.detail_current(&control)?.current {
            return Err(
                "Detail appearance requires the current build and unchanged preview assets".into(),
            );
        }
        self.compiled
            .as_ref()
            .ok_or("The successful build is no longer retained")?
            .lightmap_identity
            .output
            .as_ref()
            .map_err(Clone::clone)?
            .verify(&control)
            .map_err(|error| error.to_string())?;
        let layer = &mut self.compiled_details;
        let ready = layer
            .ready
            .as_mut()
            .ok_or("Prepare compiled details first")?;
        if distance_fade && !layer.distance_fade {
            ready.distance_fade.as_ref().map_err(Clone::clone)?;
            if let Some(mesh) = ready.geometry() {
                mesh.validate_compiled_detail_fade(&ready.records)?;
            }
        }
        if sway != layer.sway {
            if let Some(assets) = &mut ready.assets {
                assets.mesh.set_compiled_detail_sway(&ready.records, sway)?;
            } else {
                sway.validate(&ready.records)?;
            }
        }
        if layer.distance_fade != distance_fade || layer.sway != sway {
            layer.distance_fade = distance_fade;
            layer.sway = sway;
            self.drawing.scene += 1;
            self.log(actor, "Apply compiled detail appearance");
        }
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub fn set_compiled_details_lighting(
        &mut self,
        actor: Actor,
        token: u64,
        lighting: &str,
    ) -> Result<Value, String> {
        let mode = Lighting::parse(lighting)?;
        if mode == Lighting::BakedRadiance {
            return Err(
                "Baked radiance requires explicit channel, exposure and style options".into(),
            );
        }
        self.set_compiled_details_lighting_options(
            actor,
            token,
            LightingSettings {
                mode,
                ..Default::default()
            },
            None,
            false,
        )
    }

    pub fn set_compiled_details_lighting_options(
        &mut self,
        actor: Actor,
        token: u64,
        mut lighting: LightingSettings,
        style_time_seconds: Option<f64>,
        settled_dynamic_lights: bool,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_detail_token(token)?;
        if lighting.map_start_styles.is_some() {
            return Err("Use a map-start time to resolve styles from the prepared build".into());
        }
        if lighting.modulation_profile == ModulationProfile::NativeDetail
            && style_time_seconds.is_none()
        {
            return Err("Like the game blending requires Patterns of the map".into());
        }
        if settled_dynamic_lights && style_time_seconds.is_none() {
            return Err("Dynamic lights at rest require Patterns of the map".into());
        }
        if style_time_seconds.is_some() {
            if lighting.mode != Lighting::BakedRadiance {
                return Err("Map-start detail styles require Baked radiance".into());
            }
            if !lighting.style_gains.is_empty() {
                return Err("Map-start detail styles cannot use manual gains".into());
            }
        }
        self.validate_legacy_exposure_change(
            self.compiled_details.lighting.exposure_ev,
            lighting.exposure_ev,
            self.compiled_details.lighting.mode == Lighting::BakedRadiance
                && lighting.mode != Lighting::BakedRadiance,
        )?;
        lighting.style_gains.sort_by_key(|entry| entry.style);
        if self.compiled_details.worker.busy() {
            return Err(
                "Wait for the compiled detail worker before changing preview lighting".into(),
            );
        }
        let ready = self
            .compiled_details
            .ready
            .as_ref()
            .ok_or("Prepare compiled details first")?;
        if let Some(seconds) = style_time_seconds {
            let patterns = ready.authored_styles.as_ref().map_err(Clone::clone)?;
            let lights = settled_dynamic_lights
                .then(|| {
                    ready
                        .settled_detail_lights
                        .as_ref()
                        .map(Arc::clone)
                        .map_err(Clone::clone)
                })
                .transpose()?;
            lighting.map_start_styles = Some(MapStartStyles::new(patterns, seconds, lights)?);
        }
        ready.baked.colors(&ready.records, &lighting)?;
        let control = Control::default();
        if !self.detail_current(&control)?.current {
            return Err("Compiled detail lighting requires the current owned build and unchanged preview assets".into());
        }
        let build = self
            .compiled
            .as_ref()
            .ok_or("The successful build is no longer retained")?;
        build
            .lightmap_identity
            .output
            .as_ref()
            .map_err(Clone::clone)?
            .verify(&control)
            .map_err(|error| error.to_string())?;
        if let Some(error) = baked_build::source_issue_with_mode(build, SOURCE_MODE, &control) {
            return Err(error);
        }
        if lighting.modulation_profile == ModulationProfile::NativeDetail {
            if let Some(assets) = &ready.assets {
                assets.native_modulation.as_ref().map_err(Clone::clone)?;
            } else if ready.records.props.iter().any(|prop| prop.kind == 0) {
                return Err(
                    "Show the details before applying Like the game blending to model materials"
                        .into(),
                );
            } else {
                self.validate_native_card_atlas(&ready.material, &control)?;
            }
        }
        let ready = self
            .compiled_details
            .ready
            .as_mut()
            .ok_or("Prepare compiled details first")?;
        if let Some(assets) = &mut ready.assets {
            assets.mesh.set_compiled_detail_lighting_options(
                &ready.records,
                &ready.baked,
                &lighting,
            )?;
        }
        let mode = lighting.mode;
        self.compiled_details.lighting = lighting;
        self.drawing.scene += 1;
        self.log(
            actor,
            format!("Compiled detail preview lighting {}", mode.name()),
        );
        self.inspect_compiled_details(None, 0, MAX_ROWS)
    }

    pub(super) fn validate_compiled_details_hdr(&self) -> Result<(), String> {
        if !self.compiled_details.requested
            || !self.detail_context_ready()
            || self.compiled_details.lighting.mode != Lighting::BakedRadiance
        {
            return Ok(());
        }
        if !self.detail_current(&Control::default())?.current {
            return Err(
                "Compiled detail HDR requires the current owned build and unchanged preview assets"
                    .into(),
            );
        }
        let mesh = self
            .compiled_details
            .ready
            .as_ref()
            .and_then(Ready::geometry)
            .ok_or("Compiled detail HDR requires prepared geometry for the requested layer")?;
        for part in &mesh.detail_parts {
            if part.vertices.is_empty() || !self.working_region_bounds_visible(Some(part.bounds)) {
                continue;
            }
            if let Some(issue) = mesh.compiled_detail_hdr_draw_issue {
                return Err(format!(
                    "Compiled detail HDR unavailable: {}",
                    issue.message()
                ));
            }
            let ordinal = u32::try_from(part.ordinal)
                .map_err(|_| "Compiled detail HDR ordinal exceeds renderer bounds")?;
            mesh.compiled_detail_hdr
                .as_ref()
                .ok_or("Compiled detail HDR table is absent for required drawn records")?
                .validate_drawn(std::slice::from_ref(&ordinal))?;
        }
        Ok(())
    }

    pub(super) fn append_compiled_details(&mut self, mesh: &mut SceneMesh) {
        self.preflight_compiled_details();
        if !self.compiled_details.displayed {
            return;
        }
        let Some(ready) = self.compiled_details.ready.as_ref() else {
            return;
        };
        let Some(details) = ready.geometry() else {
            return;
        };
        let included = |part: &render::compiled_details::Part| {
            self.working_region_bounds_visible(Some(part.bounds))
        };
        let result = if self.compiled_details.distance_fade {
            ready
                .distance_fade
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|&fade| {
                    mesh.append_compiled_details_faded(details, &ready.records, fade, included)
                })
        } else {
            mesh.append_compiled_details_filtered(details, included)
        };
        if let Err(error) = result {
            self.compiled_details.requested = false;
            self.compiled_details.displayed = false;
            self.compiled_details.status = "unavailable";
            self.compiled_details.error = Some(baked_build::bounded_message(&error));
            if let Some(ready) = &mut self.compiled_details.ready {
                ready.assets = None;
            }
            self.drawing.scene += 1;
        }
    }
}
