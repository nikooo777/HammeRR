use std::sync::Arc;

use compiler::Control;
use render::{
    Camera, LightingChannel, ResolvedSceneDisplay, SceneMesh, ViewOptions,
    compiled_faces::{LightingData, LightingSettings, Scene, StyleGain},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use source_formats::{
    bsp::{AuthoredLightStyles, Bsp, PointLighting},
    gamefs::GameFs,
};

use super::{
    Actor, Session, baked_build, inspection_framing,
    worker::{Slot, Ticket},
};

mod assets;
mod prop_samples;
mod props;
pub use prop_samples::MAX_SAMPLE_ROWS;

pub const MAX_ROWS: usize = 64;
pub const MAX_METADATA_BYTES: usize = 32 * 1024 * 1024;
const SOURCE_MODE: baked_build::SourceVerification =
    baked_build::SourceVerification::OriginalMetadata {
        maximum_bytes: MAX_METADATA_BYTES,
    };
const DISPLAY_POLICY: &str = "Selected final BSP FACE and LIGHTING channel, without substitution. Stored style 0 defaults to unity; other omitted stored IDs default to zero. Linear RGBExp32/255 maps use face-isolated bilinear sampling at native luxel centers and static material directional reconstruction. Resolved compiled diffuse/blend and static tint multiply linear lighting times 2^EV, then one Reinhard transform and one sRGB output. No editor lighting or native appearance/adaptation parity.";
const VIEW_POLICY: &str = "The compiled surface layer replaces authored brush and terrain draw surfaces. Working regions and draw distance include whole final faces and props by their initial-pose world AABB, without clipping triangles. Camera-following uses the effective working box. Authored query filters suppress the compiled layer because native records have no authored object identity; no contributor-derived subsets are inferred. Authored hiding, selection outlines, picking, entities and helpers remain authored; native FACE ordinals are not authored identities.";
const PROP_POLICY: &str = "Final static-prop geometry uses the exact selected hardware draw LOD and native placement/skin. VHV RGB is decoded per hardware vertex as pow(2*byte/255,2.2_f32) before interpolation. Shared channel and exposure apply; static weight is fixed at 1 and FACE style gains do not affect VHV. Runtime point/spot style contributions are not simulated. Material coverage is independent of VHV alpha. Inspection is double-sided and does not claim native appearance/adaptation parity.";

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct PreparationOptions {
    #[serde(default)]
    pub compiled_static_props: bool,
    #[serde(default)]
    pub compiled_particle_lighting: bool,
    #[serde(default)]
    pub particle_lighting_only: bool,
    #[serde(default)]
    pub authored_particle_styles: bool,
    #[serde(default)]
    pub settled_dynamic_lights: bool,
    #[serde(default)]
    #[schemars(range(min = 0, max = 7))]
    pub draw_lod: u8,
}

impl PreparationOptions {
    fn validate(self) -> Result<(), String> {
        if self.particle_lighting_only
            && (!self.compiled_particle_lighting || self.compiled_static_props)
        {
            return Err(
                "Particles only requires Compiled particle lighting without Compiled static props"
                    .into(),
            );
        }
        if self.authored_particle_styles && !self.particle_lighting_only {
            return Err("Map-start styles require Particles only".into());
        }
        if self.settled_dynamic_lights && !self.authored_particle_styles {
            return Err("Settled dynamic lights require Map-start styles".into());
        }
        if self.draw_lod > 7 {
            return Err("Draw LOD must be 0–7; prepare again to change it".into());
        }
        Ok(())
    }
}

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RecordKind {
    #[default]
    Faces,
    StaticProps,
}

#[derive(Clone, Copy)]
pub enum FrameTarget {
    Face(usize),
    StaticProp(u32),
    StaticPropSample {
        prop: u32,
        section: usize,
        vertex: usize,
    },
}

struct Pending {
    token: u64,
    build: Arc<baked_build::RetainedBuild>,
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
    options: LightingSettings,
    preparation: PreparationOptions,
    sample_guide: Option<prop_samples::Guide>,
}

struct Ready {
    build: Arc<baked_build::RetainedBuild>,
    scene: Scene,
    assets: Option<assets::Prepared>,
    lighting: Option<Arc<LightingData>>,
    props: Option<props::Prepared>,
    particles: Option<Arc<PointLighting>>,
    authored_styles: Option<Arc<AuthoredLightStyles>>,
    preparation: PreparationOptions,
}

impl Ready {
    fn verify_assets(&self, control: &Control) -> Result<(), String> {
        if let Some(assets) = &self.assets {
            assets.verify(control)?;
        }
        if let Some(props) = &self.props {
            props.verify(control)?;
        }
        Ok(())
    }

    fn available_styles(&self, channel: LightingChannel) -> Result<Vec<u8>, String> {
        let mut styles = self.scene.available_styles(channel)?;
        if let Some(particles) = &self.particles {
            let particle_styles = particles
                .available_styles(channel.bsp_kind())
                .ok_or("The selected particle lighting channel is unavailable")?;
            styles.extend(particle_styles);
            styles.sort_unstable();
            styles.dedup();
        }
        Ok(styles)
    }

    fn face_settings(&self, options: &LightingSettings) -> Result<LightingSettings, String> {
        let mut settings = options.clone();
        if self.particles.is_some() {
            let face_styles = self.scene.available_styles(options.channel)?;
            settings
                .style_gains
                .retain(|gain| face_styles.contains(&gain.style));
        }
        Ok(settings)
    }

    fn validate_settings(&self, options: &LightingSettings) -> Result<(), String> {
        if self.particles.is_some() {
            options.validate()?;
            if self.preparation.authored_particle_styles && !options.style_gains.is_empty() {
                return Err("Map-start styles require an empty manual gain list".into());
            }
            let styles = self.available_styles(options.channel)?;
            if options
                .style_gains
                .iter()
                .any(|gain| !styles.contains(&gain.style))
            {
                return Err(
                    "Gains must address available face or particle style IDs in the selected channel"
                        .into(),
                );
            }
            if options.gain(0) != 1.0 {
                return Err("Compiled particle lighting requires Normal light gain 1".into());
            }
        } else {
            self.scene.validate_settings(options)?;
        }
        if let Some(props) = &self.props {
            props
                .scene
                .validate_settings(options, self.preparation.draw_lod)?;
        }
        Ok(())
    }

    fn retained_scene_bytes(&self) -> Result<usize, String> {
        self.scene
            .retained_bytes()
            .checked_add(self.assets.as_ref().map_or(0, |assets| assets.bytes))
            .and_then(|bytes| {
                bytes.checked_add(
                    self.particles
                        .as_deref()
                        .map_or(0, PointLighting::retained_bytes),
                )
            })
            .and_then(|bytes| {
                bytes.checked_add(
                    self.authored_styles
                        .as_deref()
                        .map_or(0, AuthoredLightStyles::retained_bytes),
                )
            })
            .ok_or_else(|| "Baked surface retained size overflow".into())
    }

    fn lighting_capacity(&self, options: &LightingSettings) -> Result<(), String> {
        self.validate_settings(options)?;
        let old = self
            .lighting
            .as_ref()
            .map(|lighting| lighting.cpu_byte_len())
            .transpose()?
            .unwrap_or(0);
        let new = self.scene.lighting_cpu_bytes(options.channel)?;
        let props = self
            .props
            .as_ref()
            .map(|props| {
                props
                    .scene
                    .retained_bytes()
                    .checked_add(props.bytes)
                    .and_then(|bytes| {
                        bytes.checked_add(
                            props
                                .scene
                                .mesh_bytes(options.channel, self.preparation.draw_lod)
                                .ok()?,
                        )
                    })
                    .ok_or("Compiled static-prop working size overflow")
            })
            .transpose()?
            .unwrap_or(0);
        let bytes = self
            .retained_scene_bytes()?
            .checked_add(old)
            .and_then(|bytes| bytes.checked_add(new));
        let bytes = bytes.and_then(|bytes| bytes.checked_add(props));
        if bytes.is_none_or(|bytes| bytes > render::compiled_faces::MAX_CPU_BYTES) {
            return Err(
                "Atomic baked surface lighting replacement exceeds the 256 MiB CPU working budget"
                    .into(),
            );
        }
        Ok(())
    }

    fn channel_available(&self, channel: LightingChannel) -> bool {
        self.available_styles(channel).is_ok()
            && self
                .props
                .as_ref()
                .is_none_or(|props| props.scene.available_channels().contains(&channel))
    }

    fn display_capacity(&self, options: &LightingSettings) -> Result<(), String> {
        if self.props.is_some() {
            self.lighting_capacity(options)
        } else {
            self.validate_settings(options)
        }
    }
}

pub struct Request {
    token: u64,
    build: Arc<baked_build::RetainedBuild>,
    game: Arc<GameFs>,
    control: Control,
    worker: Ticket,
    options: PreparationOptions,
}

pub struct Preparation {
    token: u64,
    build: Arc<baked_build::RetainedBuild>,
    control: Control,
    decoded: Result<Decoded, String>,
    _worker: Ticket,
}

struct Decoded {
    scene: Scene,
    assets: Option<assets::Prepared>,
    lighting: Option<Arc<LightingData>>,
    props: Option<props::Prepared>,
    particles: Option<PointLighting>,
    authored_styles: Option<AuthoredLightStyles>,
    preparation: PreparationOptions,
}

pub struct RenderGuard {
    token: u64,
    build: Arc<baked_build::RetainedBuild>,
    assets: Option<compiler::asset_sources::AssetSourceGuard>,
    prop_assets: Option<compiler::asset_sources::AssetSourceGuard>,
    preparation: PreparationOptions,
    options: LightingSettings,
    scene_key: render::SceneKey,
}

impl Request {
    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn run(self) -> Preparation {
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decode(&self.build, &self.game, self.options, &self.control)
        }))
        .unwrap_or_else(|_| Err("Baked surface preparation panicked".into()));
        Preparation {
            token: self.token,
            build: self.build,
            control: self.control,
            decoded,
            _worker: self.worker,
        }
    }
}

fn decode(
    build: &baked_build::RetainedBuild,
    game: &GameFs,
    options: PreparationOptions,
    control: &Control,
) -> Result<Decoded, String> {
    options.validate()?;
    build.verify(control, MAX_METADATA_BYTES)?;
    let bytes = baked_build::read_owned_bytes_controlled(&build.output, control)?;
    baked_build::decoded_bsp_bound(&bytes)?;
    let bsp = Bsp::parse(&bytes).map_err(|error| error.to_string())?;
    drop(bytes);
    for kind in [
        source_formats::bsp::LightingKind::Ldr,
        source_formats::bsp::LightingKind::Hdr,
    ] {
        if !bsp
            .lighting_faces(kind)
            .map_err(|error| error.to_string())?
            .is_empty()
        {
            build.origins.validate_channel(&bsp, kind)?;
        }
        control.checkpoint()?;
    }
    let transforms = compiler::initial_brush_model_transforms_controlled(&bsp, &mut || {
        control.checkpoint().map_err(std::io::Error::other)
    })?;
    let scene = Scene::decode_controlled(&bsp, &transforms, &mut || {
        control.checkpoint().map_err(std::io::Error::other)
    })?;
    let lighting_reserve = scene
        .available_channels()
        .into_iter()
        .map(|channel| scene.lighting_cpu_bytes(channel))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .unwrap_or(0);
    let remaining = render::compiled_faces::MAX_CPU_BYTES
        .checked_sub(scene.retained_bytes())
        .and_then(|bytes| bytes.checked_sub(lighting_reserve))
        .ok_or("Baked surface geometry exceeds the CPU working budget")?;
    let mut checkpoint = || control.checkpoint().map_err(std::io::Error::other);
    let mut authored_styles = options
        .authored_particle_styles
        .then(|| {
            AuthoredLightStyles::from_bsp_controlled(
                &bsp,
                options.settled_dynamic_lights,
                &mut checkpoint,
            )
            .map_err(|error| format!("Compiled particle styles: {error}"))
        })
        .transpose()?;
    let particles = options
        .compiled_particle_lighting
        .then(|| {
            PointLighting::from_bsp_controlled(&bsp, authored_styles.as_mut(), &mut checkpoint)
                .map_err(|error| format!("Compiled particle lighting: {error}"))
        })
        .transpose()?;
    let particle_bytes = particles
        .as_ref()
        .map_or(0, PointLighting::retained_bytes)
        .checked_add(
            authored_styles
                .as_ref()
                .map_or(0, AuthoredLightStyles::retained_bytes),
        )
        .ok_or("Compiled particle lighting size overflow")?;
    let remaining = remaining
        .checked_sub(particle_bytes)
        .ok_or("Compiled particle lighting exceeds the baked surface CPU budget")?;
    let assets = (!options.particle_lighting_only)
        .then(|| assets::prepare(game, &bsp, scene.materials(), remaining, control))
        .transpose()?;
    let lighting = if scene.available_channels().contains(&LightingChannel::Ldr) {
        Some(scene.lighting(&LightingSettings::default())?)
    } else {
        None
    };
    let lighting_bytes = lighting
        .as_ref()
        .map(|lighting| lighting.cpu_byte_len())
        .transpose()?
        .unwrap_or(0);
    let other_cpu_bytes = scene
        .retained_bytes()
        .checked_add(assets.as_ref().map_or(0, |assets| assets.bytes))
        .and_then(|bytes| bytes.checked_add(lighting_bytes))
        .and_then(|bytes| bytes.checked_add(particle_bytes))
        .ok_or("Baked surface working size overflow")?;
    let props = if options.compiled_static_props {
        let prepared = props::prepare(
            &bsp,
            game,
            build.prop_lighting_guard.as_ref().ok_or(
                "Compile static-prop vertex lighting before preparing compiled static props",
            )?,
            build
                .static_prop_origins
                .as_ref()
                .ok_or("Compiled static-prop source associations are unavailable; compile again")?,
            other_cpu_bytes,
            control,
        )?;
        prepared
            .scene
            .validate_settings(&LightingSettings::default(), options.draw_lod)?;
        Some(prepared)
    } else {
        None
    };
    if other_cpu_bytes > render::compiled_faces::MAX_CPU_BYTES {
        return Err("Baked surface retained geometry, materials and lighting exceed the 256 MiB CPU working budget".into());
    }
    build.verify(control, MAX_METADATA_BYTES)?;
    if let Some(assets) = &assets {
        assets.verify(control)?;
    }
    if let Some(props) = &props {
        props.verify(control)?;
    }
    Ok(Decoded {
        scene,
        assets,
        lighting,
        props,
        particles,
        authored_styles,
        preparation: options,
    })
}

impl Session {
    pub fn begin_baked_surfaces(&mut self, actor: Actor) -> Result<Request, String> {
        self.begin_baked_surfaces_with_options(actor, PreparationOptions::default())
    }

    pub fn begin_baked_surfaces_with_options(
        &mut self,
        actor: Actor,
        options: PreparationOptions,
    ) -> Result<Request, String> {
        options.validate()?;
        self.ensure_not_closing()?;
        if self.baked_surfaces.worker.busy() {
            return Err("Wait for the baked surface worker to finish".into());
        }
        let control = Control::default();
        let state = baked_build::build_state_controlled(self, SOURCE_MODE, &control)?;
        if state["current"] != true {
            return Err(
                "Baked surfaces require a current successful owned build; compile again".into(),
            );
        }
        let build = baked_build::RetainedBuild::capture(
            self.compiled
                .as_ref()
                .ok_or("Compile the map before preparing baked surfaces")?,
        )?;
        build.verify(&control, MAX_METADATA_BYTES)?;
        let worker = self
            .baked_surfaces
            .worker
            .begin()
            .ok_or("Baked surface worker is busy")?;
        self.reset_baked_surfaces();
        self.baked_surfaces.preparation = options;
        let token = self.baked_surfaces.serial;
        self.baked_surfaces.status = "loading";
        self.baked_surfaces.pending = Some(Pending {
            token,
            build: build.clone(),
            control: control.clone(),
        });
        self.log(actor, "Prepare baked surfaces");
        Ok(Request {
            token,
            build,
            game: self.game.clone(),
            control,
            worker,
            options,
        })
    }

    pub fn finish_baked_surfaces(
        &mut self,
        actor: Actor,
        prepared: Preparation,
    ) -> Result<Value, String> {
        let matches = self.baked_surfaces.pending.as_ref().is_some_and(|pending| {
            pending.token == prepared.token && Arc::ptr_eq(&pending.build, &prepared.build)
        });
        if !matches {
            return Err("Baked surface result belongs to an expired request".into());
        }
        let cancelled = self.baked_surfaces.status == "cancelling" && prepared.control.cancelled();
        self.baked_surfaces.pending = None;
        let current = !self.closing
            && self
                .compiled
                .as_ref()
                .is_some_and(|build| build.lightmap_identity.token == prepared.build.token)
            && baked_build::build_state_controlled(self, SOURCE_MODE, &Control::default())
                .is_ok_and(|state| state["current"] == true);
        let result = if cancelled {
            Err((
                "cancelled",
                "Baked surface preparation cancelled".to_owned(),
            ))
        } else if prepared.control.cancelled() || !current {
            Err((
                "stale",
                "The owned build or sources changed during baked surface preparation".to_owned(),
            ))
        } else {
            prepared
                .decoded
                .and_then(|decoded| {
                    prepared
                        .build
                        .verify(&prepared.control, MAX_METADATA_BYTES)?;
                    if let Some(assets) = &decoded.assets {
                        assets.verify(&prepared.control)?;
                    }
                    if let Some(props) = &decoded.props {
                        props.verify(&prepared.control)?;
                    }
                    Ok(decoded)
                })
                .map_err(|error| ("unavailable", error))
        };
        match result {
            Ok(decoded) => {
                self.baked_surfaces.ready = Some(Ready {
                    build: prepared.build,
                    scene: decoded.scene,
                    assets: decoded.assets,
                    lighting: decoded.lighting,
                    props: decoded.props,
                    particles: decoded.particles.map(Arc::new),
                    authored_styles: decoded.authored_styles.map(Arc::new),
                    preparation: decoded.preparation,
                });
                self.baked_surfaces.status = "prepared";
                self.baked_surfaces.error = None;
            }
            Err((status, error)) => {
                self.baked_surfaces.status = status;
                self.baked_surfaces.error = Some(baked_build::bounded_message(&error));
            }
        }
        self.scene_serial += 1;
        self.log(
            actor,
            format!("Baked surfaces {}", self.baked_surfaces.status),
        );
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    fn baked_surface_token(&self) -> Option<String> {
        (!self.baked_surfaces.status.is_empty() && self.baked_surfaces.status != "not_loaded")
            .then(|| self.baked_surfaces.serial.to_string())
    }

    fn check_baked_surface_token(&self, token: u64) -> Result<(), String> {
        if token != self.baked_surfaces.serial || self.baked_surface_token().is_none() {
            return Err("Baked surface token is expired; inspect again".into());
        }
        Ok(())
    }

    pub fn fail_baked_surfaces(
        &mut self,
        actor: Actor,
        token: u64,
        message: String,
    ) -> Result<Value, String> {
        self.check_baked_surface_token(token)?;
        let pending = self
            .baked_surfaces
            .pending
            .take()
            .ok_or("No baked surface preparation is active")?;
        let _ = pending.control.cancel();
        self.baked_surfaces.status = "unavailable";
        self.baked_surfaces.error = Some(baked_build::bounded_message(&message));
        self.scene_serial += 1;
        self.log(actor, "Baked surface worker could not start");
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    pub fn cancel_baked_surfaces(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.check_baked_surface_token(token)?;
        self.baked_surfaces
            .pending
            .as_ref()
            .ok_or("No baked surface preparation is active")?
            .control
            .cancel()?;
        self.baked_surfaces.status = "cancelling";
        self.log(actor, "Cancel baked surface preparation");
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    pub fn clear_baked_surfaces(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.check_baked_surface_token(token)?;
        self.reset_baked_surfaces();
        self.log(actor, "Clear baked surfaces");
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    pub(super) fn reset_baked_surfaces(&mut self) {
        if let Some(pending) = self.baked_surfaces.pending.take() {
            let _ = pending.control.cancel();
        }
        self.baked_surfaces.serial = self.baked_surfaces.serial.wrapping_add(1);
        self.baked_surfaces.ready = None;
        self.baked_surfaces.requested = false;
        self.baked_surfaces.displayed = false;
        self.baked_surfaces.options = LightingSettings::default();
        self.baked_surfaces.preparation = PreparationOptions::default();
        self.baked_surfaces.sample_guide = None;
        self.baked_surfaces.status = "not_loaded";
        self.baked_surfaces.error = None;
        self.scene_serial += 1;
    }

    fn baked_surface_context_ready(&self) -> bool {
        self.baked_surface_suppression_reason().is_none()
    }

    fn baked_surface_suppression_reason(&self) -> Option<&'static str> {
        if self.working_region_query_active() {
            return Some(
                "Clear the working-region query filter to show baked surfaces; final native faces and props have no authored object identity",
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
            || self.property_draft().is_some()
            || self.ensure_partitions_resolved().is_err()
        {
            return Some("Use Objects mode and finish editing tools/drafts");
        }
        None
    }

    fn baked_surface_current(&self, control: &Control) -> Result<(Value, Value, bool), String> {
        let mut build = baked_build::build_state_controlled(self, SOURCE_MODE, control)?;
        let mut assets =
            json!({"status":"not_observed","compiler_provenance":false,"diagnostics":[]});
        if let Some(ready) = &self.baked_surfaces.ready {
            if build["token"].as_str() != Some(ready.build.token.to_string().as_str()) {
                build["current"] = json!(false);
                build["status"] = json!("unavailable");
            }
            match ready.verify_assets(control) {
                Ok(()) => {
                    assets["status"] = json!(if ready.assets.is_some() {
                        "current"
                    } else {
                        "not_required"
                    })
                }
                Err(error) => {
                    assets["status"] = json!("stale");
                    assets["diagnostics"] = json!([baked_build::bounded_message(&error)]);
                }
            }
        }
        let current = build["current"] == true && assets["status"] != "stale";
        Ok((build, assets, current))
    }

    pub fn preflight_baked_surfaces(&mut self) {
        if self.baked_surfaces.pending.is_none() && self.baked_surfaces.ready.is_none() {
            return;
        }
        let observed = self.baked_surface_current(&Control::default());
        let current = observed.as_ref().is_ok_and(|(_, _, current)| *current);
        if !current {
            if self.baked_surfaces.sample_guide.take().is_some() {
                self.scene_serial += 1;
            }
            if let Some(pending) = &self.baked_surfaces.pending {
                let _ = pending.control.cancel();
            }
            self.baked_surfaces.requested = false;
            if observed
                .as_ref()
                .is_ok_and(|(build, _, _)| build["status"] == "unavailable")
            {
                self.baked_surfaces.ready = None;
                self.baked_surfaces.status = "unavailable";
                self.baked_surfaces.error = Some(
                    "The compiled output changed or is no longer owned; compile and prepare again"
                        .into(),
                );
            }
        }
        let displayed = current
            && self.baked_surface_context_ready()
            && self.baked_surfaces.requested
            && self
                .baked_surfaces
                .ready
                .as_ref()
                .is_some_and(|ready| ready.lighting.is_some());
        if displayed != self.baked_surfaces.displayed {
            self.baked_surfaces.displayed = displayed;
            self.scene_serial += 1;
        }
    }

    pub fn baked_surfaces_observation(&self) -> Value {
        let view = self.view();
        let camera = self.camera();
        let display = self.resolve_scene_display_for_render(view, &camera);
        let mut report = self.baked_surfaces_observation_for_display(view, camera, &display);
        report["active_pane"] = json!(self.active_view_pane());
        report
    }

    fn baked_surfaces_observation_for_display(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: &Result<ResolvedSceneDisplay, String>,
    ) -> Value {
        json!({"token":self.baked_surface_token(),"status":if self.baked_surfaces.requested && !self.baked_surface_context_ready(){"context_suppressed"}else if self.baked_surfaces.status.is_empty(){"not_loaded"}else{self.baked_surfaces.status},
            "worker_active":self.baked_surfaces.worker.busy(),"requested":self.baked_surfaces.requested,"displayed":self.compiled_preview_visible(),
            "complete":self.baked_surfaces.ready.is_some(),"error":self.baked_surfaces.error,"lighting_options":self.baked_surfaces.options,"preparation_options":self.baked_surfaces.preparation,"prop_sample_guide":self.prop_sample_guide_report_for_display(view.authored_models,display),
            "scene_display":view.scene_display,"camera":super::view_layout::camera_report(&camera),"surface_view":view.surface.name(),
            "effective_exposure_ev":display.as_ref().ok().map(|display|if display.active {f64::from(display.effective_exposure_ev(self.baked_surfaces.options.exposure_ev as f32))}else{self.baked_surfaces.options.exposure_ev}),
            "hdr_active":display.as_ref().is_ok_and(|display|display.active),"exposure_error":display.as_ref().err(),
            "context_ready":self.baked_surface_context_ready(),"suppression_reason":self.baked_surface_suppression_reason(),"working_region":self.working_region_configuration(),"build":self.compiled_world_light_observation()})
    }

    pub fn baked_surfaces_options_report(&self) -> Value {
        let display = self.resolve_scene_display_for_render(self.view(), &self.camera());
        let mut report = self.baked_surfaces_options_report_for_display(&display);
        report["active_pane"] = json!(self.active_view_pane());
        report["panes"] = json!(self.visible_view_panes().iter().map(|pane| {
            let display = self.resolve_scene_display_for_render(self.view(), &pane.camera);
            let exposure = self.baked_surfaces_options_report_for_display(&display);
            json!({"index":pane.index,"active":pane.index==self.active_view_pane(),"projection":pane.camera.projection.name(),"effective_exposure_ev":exposure["effective_exposure_ev"],"exposure_owner":exposure["exposure_owner"],"display_curve":exposure["display_curve"],"hdr_active":exposure["hdr_active"],"error":display.as_ref().err()})
        }).collect::<Vec<_>>());
        report
    }

    fn baked_surfaces_options_report_for_display(
        &self,
        display: &Result<ResolvedSceneDisplay, String>,
    ) -> Value {
        let ready = self.baked_surfaces.ready.as_ref();
        let options = &self.baked_surfaces.options;
        let particle_styles = ready.is_some_and(|ready| ready.particles.is_some());
        let authored_styles = self.baked_surfaces.preparation.authored_particle_styles;
        let available_styles = ready.and_then(|ready| ready.available_styles(options.channel).ok());
        let effective_style_gains = available_styles
            .as_ref()
            .filter(|_| !authored_styles && ready.is_some_and(|ready| ready.lighting.is_some()))
            .map(|styles| {
                styles
                    .iter()
                    .map(|&style| StyleGain {
                        style,
                        gain: options.gain(style),
                    })
                    .collect::<Vec<_>>()
            });
        json!({"settings":options,"channel":options.channel,"exposure_ev":options.exposure_ev,"style_gains":options.style_gains,
            "requested_channel":options.channel,"effective_channel":ready.and_then(|ready|ready.lighting.as_ref()).map(|lighting|lighting.channel),
            "requested_exposure_ev":options.exposure_ev,"effective_exposure_ev":display.as_ref().ok().map(|display|if display.active {f64::from(display.effective_exposure_ev(options.exposure_ev as f32))}else{options.exposure_ev}),
            "hdr_active":display.as_ref().is_ok_and(|display|display.active),"exposure_owner":display.as_ref().ok().map(|display|if display.active {display.exposure_owner()}else{"baked_surfaces"}),
            "display_curve":display.as_ref().ok().map(|_|"reinhard_per_channel"),"exposure_error":display.as_ref().err(),
            "available_styles":available_styles,
            "effective_style_gains":effective_style_gains,
            "channels":([LightingChannel::Ldr,LightingChannel::Hdr].map(|channel|json!({"channel":channel,"available":ready.is_some_and(|ready|ready.channel_available(channel))}))),
            "available":ready.is_some_and(|ready|ready.lighting.is_some()),"unavailable_reason":ready.and_then(|ready|ready.validate_settings(options).err()),
            "reconstruction":"auto_material_directional","sampling":"face_isolated_bilinear_native_luxel_centers",
            "material":render::compiled_faces::materials::POLICY,
            "style_zero_policy":if particle_styles {"fixed_unity"}else{"implicit_unity_unless_explicit_gain"},
            "styles_apply_to":if authored_styles {"authored_particle_timeline"}else if particle_styles {"faces_and_compiled_particle_tint"}else{"faces"},
            "display_policy":if display.as_ref().is_ok_and(|display|display.active) {"Selected FACE/prop content and style composition remain linear through material multiplication, fog and translucency, then receive shared scene exposure and one Reinhard display pass; no native appearance/adaptation parity"}else{DISPLAY_POLICY},
            "static_props":{"enabled":self.baked_surfaces.preparation.compiled_static_props,"draw_lod":self.baked_surfaces.preparation.draw_lod,"static_weight":1,"style_decomposition":false,"runtime_direct_lighting":"not_simulated","policy":PROP_POLICY}})
    }

    pub fn baked_surfaces_render_report(&self, view: ViewOptions) -> Value {
        let camera = self.camera();
        let display = self.resolve_scene_display_for_render(view, &camera);
        self.baked_surfaces_render_report_for_display(view, camera, display)
    }

    pub fn baked_surfaces_render_report_for_render(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: ResolvedSceneDisplay,
    ) -> Value {
        self.baked_surfaces_render_report_for_display(view, camera, Ok(display))
    }

    fn baked_surfaces_render_report_for_display(
        &self,
        view: ViewOptions,
        camera: Camera,
        display: Result<ResolvedSceneDisplay, String>,
    ) -> Value {
        let surfaces = self.baked_surfaces.ready.as_ref().and_then(|ready| {
            ready
                .scene
                .surfaces(self.baked_surfaces.options.channel)
                .ok()
        });
        let guide = self.prop_sample_guide_report_for_display(view.authored_models, &display);
        let state = self.baked_surfaces_observation_for_display(view, camera, &display);
        json!({"state":state,"lighting":self.baked_surfaces_options_report_for_display(&display),"applied":self.baked_surfaces_visible() && display.is_ok(),"surface_view":view.surface.name(),"projection":camera.projection.name(),
            "surface_count":surfaces.map(<[_]>::len),"visible_surface_count":surfaces.map(|surfaces|surfaces.iter().filter(|surface|self.baked_surface_in_region(surface)).count()),
            "view_policy":VIEW_POLICY,"prop_sample_guide":guide})
    }

    pub fn inspect_baked_surfaces(
        &mut self,
        token: Option<u64>,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        self.inspect_baked_surface_records(token, RecordKind::Faces, offset, limit)
    }

    pub fn inspect_baked_surface_records(
        &mut self,
        token: Option<u64>,
        record_kind: RecordKind,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        if !(1..=MAX_ROWS).contains(&limit) || offset.checked_add(limit).is_none() {
            return Err("Baked surface page must have 1–64 rows without overflow".into());
        }
        if let Some(token) = token {
            self.check_baked_surface_token(token)?;
        } else if offset != 0 {
            return Err("Retained surface pages require the returned preparation token".into());
        }
        self.preflight_baked_surfaces();
        let (build, assets, current) = self.baked_surface_current(&Control::default())?;
        let ready = self.baked_surfaces.ready.as_ref();
        let surfaces = ready
            .filter(|ready| {
                ready
                    .scene
                    .available_channels()
                    .contains(&self.baked_surfaces.options.channel)
            })
            .map(|ready| ready.scene.surfaces(self.baked_surfaces.options.channel))
            .transpose()?;
        let prop_scene = ready
            .and_then(|ready| ready.props.as_ref())
            .map(|props| &props.scene);
        let total = match record_kind {
            RecordKind::Faces => surfaces.map(<[_]>::len),
            RecordKind::StaticProps => prop_scene.map(|scene| scene.props().len()),
        };
        if offset > total.unwrap_or(0) {
            return Err(
                "Baked surface page offset exceeds the selected retained record table".into(),
            );
        }
        let rows = if record_kind == RecordKind::Faces {
            surfaces.unwrap_or_default().iter().skip(offset).take(limit).map(|surface| {
            let material = ready.and_then(|ready|ready.scene.materials().get(surface.material));
            let mut origins = [0usize;4];
            if let Some(contributors) = ready.and_then(|ready|ready.build.origins.contributors(surface.ordinal)) {
                for origin in contributors {
                    let index = match origin {
                        compiler::face_origins::Origin::Root{..} => 0,
                        compiler::face_origins::Origin::Instance{..} => 1,
                        compiler::face_origins::Origin::GeneratedRegion{..} => 2,
                        compiler::face_origins::Origin::Unresolved{..} => 3,
                    };
                    origins[index]+=1;
                }
            }
            json!({"record_kind":"faces","face":surface.ordinal,"model":surface.model,"material":material.map(|material|material.name.as_str()),
                "receiver":if surface.terrain{"terrain"}else if surface.model==0{"world_detail"}else{"brush_model"},
                "bounds":[surface.mins,surface.maxs],"vertices":surface.vertices,"triangles":surface.triangles,
                "lightmap_dimensions":surface.dimensions,"maps":surface.maps,"styles":surface.styles,"frame_available":current,
                "missing_surface_samples":surface.missing_surface_samples,"in_working_region":self.baked_surface_in_region(surface),
                "authored_identity":null,"source_contributors":{"root":origins[0],"instance":origins[1],"generated_region":origins[2],"unresolved":origins[3]},"source_policy":"many_to_many_contributors_without_authored_footprint_or_vertex_correspondence"})
        }).collect::<Vec<_>>()
        } else {
            let display = self.resolve_scene_display_for_render(self.view(), &self.camera())?;
            prop_scene.map(|scene| scene.props().iter().skip(offset).take(limit).map(|prop| {
                let bounds = scene.bounds(self.baked_surfaces.preparation.draw_lod, Some(prop.ordinal), |_|true)?;
                let sample = scene.draw_lod_sample(prop.ordinal, self.baked_surfaces.preparation.draw_lod, &self.baked_surfaces.options, Some(display))?;
                Ok(json!({"record_kind":"static_props","prop":prop.ordinal,"model":prop.model_name,"receiver":"static_prop",
                    "bounds":bounds,"draw_lod":self.baked_surfaces.preparation.draw_lod,"available_lods":prop.lods,"frame_available":current && bounds.is_some(),
                    "skin":prop.skin,"origin":prop.origin,"angles":prop.angles,"all_lod_vertices":prop.vertices,"all_lod_triangles":prop.triangles,
                    "sample":sample,"sample_scope":"first_hardware_vertex_of_selected_draw_lod",
                    "in_working_region":self.baked_prop_in_region(prop),"authored_identity":null,"static_weight":1,"style_decomposition":false,
                    "lighting_channel":self.baked_surfaces.options.channel,"lighting_policy":PROP_POLICY,
                    "face_density":null,"face_smoothing":null,"raw_colors":"inspect_baked_prop_vertices retains exact stored BGRA bytes and sections"}))
            }).collect::<Result<Vec<_>,String>>()).transpose()?.unwrap_or_default()
        };
        let status = if ready.is_some() && !current {
            "stale"
        } else if self.baked_surfaces.requested && !self.baked_surface_context_ready() {
            "context_suppressed"
        } else if self.baked_surfaces.status.is_empty() {
            "not_loaded"
        } else {
            self.baked_surfaces.status
        };
        let mut report = json!({"status":status,"token":self.baked_surface_token(),"build":build,"preview_assets":assets,"current":current,
            "requested":self.baked_surfaces.requested,"displayed":self.baked_surfaces.displayed,"worker_active":self.baked_surfaces.worker.busy(),
            "complete":ready.is_some(),"error":self.baked_surfaces.error,"lighting_options":self.baked_surfaces.options,"preparation_options":self.baked_surfaces.preparation,"lighting":self.baked_surfaces_options_report(),
            "prepare_available":build["current"]==true && !self.baked_surfaces.worker.busy(),"prepare_unavailable_reason":if self.baked_surfaces.worker.busy(){Some("Wait for the baked surface worker")}else if build["current"]!=true{Some("Compile a current successful owned build first")}else{None},
            "suppression_reason":self.baked_surface_suppression_reason(),
            "record_kind":record_kind,"page":{"record_kind":record_kind,"offset":offset,"limit":limit,"total":total,"returned":rows.len(),"next_offset":total.filter(|total|offset+rows.len()<*total).map(|_|offset+rows.len()),"rows":rows},
            "record_unavailable_reason":if record_kind == RecordKind::StaticProps && prop_scene.is_none(){Some("Prepare with Compiled static props enabled to inspect static props")}else{None},
            "counts":surfaces.map(|surfaces|json!({"faces":surfaces.len(),"world_detail":surfaces.iter().filter(|surface|surface.model==0&&!surface.terrain).count(),"terrain":surfaces.iter().filter(|surface|surface.terrain).count(),"brush_model":surfaces.iter().filter(|surface|surface.model!=0&&!surface.terrain).count()})),
            "retained_geometry_bytes":ready.map(|ready|ready.scene.retained_bytes()+ready.props.as_ref().map_or(0,|props|props.scene.retained_bytes())),"preview_resources_bytes":ready.map(|ready|ready.assets.as_ref().map_or(0,|assets|assets.bytes)+ready.props.as_ref().map_or(0,|props|props.bytes)),
            "region_faces":surfaces.map(|surfaces|surfaces.iter().filter(|surface|self.baked_surface_in_region(surface)).count()),
            "static_props":{"total":prop_scene.map(|scene|scene.props().len()),"region_props":prop_scene.map(|scene|scene.props().iter().filter(|prop|self.baked_prop_in_region(prop)).count()),"policy":PROP_POLICY},
            "view_policy":VIEW_POLICY,"working_region":self.working_region_summary(),
            "limits":{"rows":MAX_ROWS,"bsp_bytes":baked_build::MAX_BSP_BYTES,"metadata_bytes":MAX_METADATA_BYTES,"preview_source_bytes":assets::MAX_ASSET_BYTES,"decoded_texture_bytes":assets::MAX_DECODED_BYTES,"asset_file_bytes":assets::MAX_ASSET_FILE_BYTES,"cpu_scene_bytes":render::compiled_faces::MAX_CPU_BYTES,"gpu_scene_bytes":render::compiled_faces::MAX_GPU_BYTES,"active_workers":1}});
        let (build, assets, current) = self.baked_surface_current(&Control::default())?;
        if !current {
            self.preflight_baked_surfaces();
            report["displayed"] = json!(false);
            report["status"] = json!(if self.baked_surfaces.ready.is_some() {
                "stale"
            } else if self.baked_surfaces.status.is_empty() {
                "not_loaded"
            } else {
                self.baked_surfaces.status
            });
            if self.baked_surfaces.ready.is_none() {
                report["complete"] = json!(false);
                report["page"] = json!({"offset":offset,"limit":limit,"total":null,"returned":0,"next_offset":null,"rows":[]});
                for field in [
                    "counts",
                    "retained_geometry_bytes",
                    "preview_resources_bytes",
                    "static_props",
                ] {
                    report[field] = Value::Null;
                }
            }
        }
        report["build"] = build;
        report["preview_assets"] = assets;
        report["current"] = json!(current);
        report["prop_sample_guide"] = self.prop_sample_guide_report(self.view.authored_models);
        Ok(report)
    }

    pub fn set_baked_surfaces_options(
        &mut self,
        actor: Actor,
        token: u64,
        mut options: LightingSettings,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_baked_surface_token(token)?;
        options.validate()?;
        self.validate_legacy_exposure_change(
            self.baked_surfaces.options.exposure_ev,
            options.exposure_ev,
            false,
        )?;
        options.style_gains.sort_by_key(|gain| gain.style);
        if self.baked_surfaces.worker.busy() {
            return Err("Wait for the baked surface worker before changing lighting".into());
        }
        let ready = self
            .baked_surfaces
            .ready
            .as_ref()
            .ok_or("Prepare baked surfaces first")?;
        let face_settings = ready.face_settings(&options)?;
        let lighting = if let Some(lighting) = &ready.lighting
            && face_settings == ready.face_settings(&self.baked_surfaces.options)?
        {
            ready.validate_settings(&options)?;
            lighting.clone()
        } else {
            ready.lighting_capacity(&options)?;
            ready.scene.lighting(&face_settings)?
        };
        let control = Control::default();
        if !self.baked_surface_current(&control)?.2 {
            return Err("Baked surface settings require the current owned build and unchanged preview assets".into());
        }
        ready.build.verify(&control, MAX_METADATA_BYTES)?;
        ready.verify_assets(&control)?;
        let ready = self
            .baked_surfaces
            .ready
            .as_mut()
            .ok_or("Prepare baked surfaces first")?;
        ready.lighting = Some(lighting);
        self.baked_surfaces.options = options;
        self.scene_serial += 1;
        self.log(actor, "Set baked surface lighting");
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    pub fn set_baked_surfaces_visible(
        &mut self,
        actor: Actor,
        token: u64,
        visible: bool,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_baked_surface_token(token)?;
        if visible {
            self.inspection_viewport_ready("showing baked surfaces")?;
            if let Some(reason) = self.baked_surface_suppression_reason() {
                return Err(reason.into());
            }
            let control = Control::default();
            if !self.baked_surface_current(&control)?.2 {
                return Err("Show baked surfaces requires the current owned build and unchanged preview assets".into());
            }
            let ready = self
                .baked_surfaces
                .ready
                .as_ref()
                .ok_or("Prepare baked surfaces first")?;
            ready.display_capacity(&self.baked_surfaces.options)?;
            if ready.lighting.is_none() {
                return Err("Choose an available baked surface channel first".into());
            }
            ready.build.verify(&control, MAX_METADATA_BYTES)?;
            ready.verify_assets(&control)?;
        }
        self.baked_surfaces.requested = visible;
        self.baked_surfaces.displayed = visible;
        if visible {
            self.baked_surfaces.status = "ready";
        }
        self.scene_serial += 1;
        self.log(
            actor,
            if visible {
                "Show baked surfaces"
            } else {
                "Hide baked surfaces"
            },
        );
        self.inspect_baked_surfaces(None, 0, MAX_ROWS)
    }

    pub fn frame_baked_surface(
        &mut self,
        actor: Actor,
        token: u64,
        face: usize,
        aspect: f32,
    ) -> Result<Value, String> {
        self.frame_baked_surface_record(actor, token, FrameTarget::Face(face), aspect)
    }

    pub fn frame_baked_surface_record(
        &mut self,
        actor: Actor,
        token: u64,
        target: FrameTarget,
        aspect: f32,
    ) -> Result<Value, String> {
        self.ensure_not_closing()?;
        self.check_baked_surface_token(token)?;
        inspection_framing::validate_aspect(aspect)?;
        self.inspection_viewport_ready("framing a baked surface")?;
        let control = Control::default();
        if !self.baked_surface_current(&control)?.2 {
            return Err(
                "Framing requires the current owned build and unchanged preview assets".into(),
            );
        }
        let ready = self
            .baked_surfaces
            .ready
            .as_ref()
            .ok_or("Prepare baked surfaces first")?;
        let mut sample_record = None;
        let (bounds, kind, ordinal) = match target {
            FrameTarget::Face(face) => {
                let surface = ready
                    .scene
                    .surfaces(self.baked_surfaces.options.channel)?
                    .iter()
                    .find(|surface| surface.ordinal == face)
                    .ok_or("Baked surface FACE ordinal is unavailable in this channel")?;
                ([surface.mins, surface.maxs], RecordKind::Faces, face)
            }
            FrameTarget::StaticProp(prop) => {
                let props = ready
                    .props
                    .as_ref()
                    .ok_or("Prepare with Compiled static props enabled first")?;
                let bounds = props
                    .scene
                    .bounds(ready.preparation.draw_lod, Some(prop), |_| true)?
                    .ok_or("Baked static-prop ordinal has no prepared mesh bounds")?;
                (bounds, RecordKind::StaticProps, prop as usize)
            }
            FrameTarget::StaticPropSample {
                prop,
                section,
                vertex,
            } => {
                let sample = self.prepared_prop_sample(prop, section, vertex)?;
                let point = glam::Vec3::from_array(sample.position);
                let half = glam::Vec3::splat(inspection_framing::ORIGIN_HALF_EXTENT);
                let bounds = [(point - half).to_array(), (point + half).to_array()];
                sample_record = Some(sample);
                (bounds, RecordKind::StaticProps, prop as usize)
            }
        };
        let mins = glam::Vec3::from_array(bounds[0]);
        let maxs = glam::Vec3::from_array(bounds[1]);
        let camera = self.inspection_frame_camera(mins, maxs, aspect, "Baked surface")?;
        ready.build.verify(&control, MAX_METADATA_BYTES)?;
        ready.verify_assets(&control)?;
        self.try_set_camera(camera)?;
        self.log(actor, format!("Frame baked surface {kind:?} {ordinal}"));
        let mut report = json!({"token":token.to_string(),"record_kind":kind,"channel":self.baked_surfaces.options.channel,"bounds":bounds,"camera":{"position":camera.position.to_array(),"yaw_degrees":camera.yaw_degrees,"pitch_degrees":camera.pitch_degrees}});
        report[if kind == RecordKind::Faces {
            "face"
        } else {
            "prop"
        }] = json!(ordinal);
        if let Some(sample) = sample_record {
            report["frame_target"] = json!("hardware_sample");
            report["sample"] = json!(sample);
        }
        Ok(report)
    }

    pub(super) fn baked_surfaces_visible(&self) -> bool {
        self.compiled_preview_visible() && !self.baked_surfaces.preparation.particle_lighting_only
    }

    fn compiled_preview_visible(&self) -> bool {
        self.baked_surfaces.displayed && self.baked_surface_context_ready()
    }

    pub(super) fn baked_particle_tint(
        &self,
        allow_compiled_preview: bool,
        position: [f32; 3],
        moving: bool,
        remaining: &mut usize,
    ) -> Result<render::particle_preview::Tint, String> {
        use render::particle_preview::Tint;

        if !allow_compiled_preview
            || !self.compiled_preview_visible()
            || !self.baked_surfaces.preparation.compiled_particle_lighting
        {
            return Ok(Tint::Standalone);
        }
        let ready = self
            .baked_surfaces
            .ready
            .as_ref()
            .ok_or("Compiled particle lighting preparation is unavailable")?;
        let lighting = ready
            .particles
            .as_ref()
            .ok_or("Compiled particle lighting preparation is unavailable")?;
        let options = &self.baked_surfaces.options;
        let channel = options.channel.bsp_kind();
        if ready.preparation.authored_particle_styles {
            let styles = ready
                .authored_styles
                .as_ref()
                .ok_or("Map-start particle styles are unavailable")?;
            return Ok(Tint::authored_compiled(lighting, styles, channel));
        }
        let mut gains = [0.0; 64];
        gains[0] = 1.0;
        for gain in &options.style_gains {
            gains[usize::from(gain.style)] = gain.gain as f32;
        }
        if moving {
            return Ok(Tint::moving_compiled(lighting, channel, gains));
        }
        lighting
            .sample(channel, position, &gains, remaining)
            .map(Tint::Compiled)
            .map_err(|error| format!("Compiled particle lighting: {error}"))
    }

    pub(super) fn baked_static_prop_replaces(
        &self,
        matches: impl Fn(&compiler::entity_origins::Origin) -> bool,
    ) -> bool {
        self.baked_surfaces_visible()
            && self
                .baked_surfaces
                .ready
                .as_ref()
                .and_then(|ready| ready.props.as_ref())
                .is_some_and(|props| {
                    props.replacements.iter().any(|(ordinal, origin)| {
                        matches(origin)
                            && props
                                .scene
                                .props()
                                .iter()
                                .find(|prop| prop.ordinal == *ordinal)
                                .is_some_and(|prop| self.baked_prop_in_region(prop))
                    })
                })
    }

    pub fn baked_surfaces_render_guard(
        &self,
        view: ViewOptions,
    ) -> Result<Option<RenderGuard>, String> {
        if !self.compiled_preview_visible() {
            return Ok(None);
        }
        let ready = self
            .baked_surfaces
            .ready
            .as_ref()
            .ok_or("Prepared baked surfaces were retired")?;
        let control = Control::default();
        ready.build.verify_metadata(&control, MAX_METADATA_BYTES)?;
        ready.verify_assets(&control)?;
        Ok(Some(RenderGuard {
            token: self.baked_surfaces.serial,
            build: ready.build.clone(),
            assets: ready.assets.as_ref().map(|assets| assets.guard.clone()),
            prop_assets: ready.props.as_ref().map(|props| props.guard.clone()),
            preparation: self.baked_surfaces.preparation,
            options: self.baked_surfaces.options.clone(),
            scene_key: self.render_scene_key(view),
        }))
    }

    pub fn verify_baked_surfaces_render(
        &mut self,
        guard: Option<&RenderGuard>,
        view: ViewOptions,
    ) -> Result<(), String> {
        let Some(guard) = guard else {
            return Ok(());
        };
        let control = Control::default();
        let result = (|| {
            guard.build.verify_metadata(&control, MAX_METADATA_BYTES)?;
            if let Some(assets) = &guard.assets {
                assets
                    .verify_original_metadata(&control, MAX_METADATA_BYTES)
                    .map_err(|error| error.to_string())?;
            }
            if let Some(assets) = &guard.prop_assets {
                assets
                    .verify_original_metadata(&control, MAX_METADATA_BYTES)
                    .map_err(|error| error.to_string())?;
            }
            if self.baked_surfaces.serial != guard.token
                || self.render_scene_key(view) != guard.scene_key
                || self.baked_surfaces.options != guard.options
                || self.baked_surfaces.preparation != guard.preparation
                || !self.compiled_preview_visible()
                || !self.baked_surface_context_ready()
                || !self.baked_surface_current(&control)?.2
                || self
                    .baked_surfaces
                    .ready
                    .as_ref()
                    .is_none_or(|ready| !Arc::ptr_eq(&ready.build, &guard.build))
            {
                return Err("Baked surface state changed while rendering; render again".into());
            }
            Ok(())
        })();
        if result.is_err() {
            self.preflight_baked_surfaces();
        }
        result
    }

    fn baked_surface_in_region(&self, surface: &render::compiled_faces::SurfaceInfo) -> bool {
        self.baked_bounds_in_region(surface.mins, surface.maxs)
    }

    fn baked_prop_in_region(&self, prop: &render::compiled_faces::props::PropInfo) -> bool {
        self.baked_bounds_in_region(prop.mins, prop.maxs)
    }

    fn baked_bounds_in_region(&self, mins: [f32; 3], maxs: [f32; 3]) -> bool {
        self.working_region_bounds_visible(Some([
            glam::DVec3::from_array(mins.map(f64::from)),
            glam::DVec3::from_array(maxs.map(f64::from)),
        ]))
    }

    pub(super) fn append_baked_surfaces(
        &mut self,
        mesh: &mut SceneMesh,
        authored_models: bool,
    ) -> Result<(), String> {
        let result = (|| {
            let ready = self
                .baked_surfaces
                .ready
                .as_ref()
                .ok_or("Prepared baked surfaces were retired")?;
            let lighting = ready
                .lighting
                .as_ref()
                .ok_or("Baked surface lighting is unavailable")?;
            let assets = ready
                .assets
                .as_ref()
                .ok_or("Compiled surface materials were not prepared")?;
            ready.display_capacity(&self.baked_surfaces.options)?;
            ready
                .scene
                .append_prepared_filtered(mesh, &assets.materials, lighting.clone(), |surface| {
                    self.baked_surface_in_region(surface)
                })
                .and_then(|()| {
                    if let Some(props) = &ready.props
                        && authored_models
                    {
                        let decoded = props
                            .materials
                            .iter()
                            .flatten()
                            .try_fold(0usize, |bytes, material| {
                                bytes.checked_add(material.decoded_bytes())
                            })
                            .ok_or("Compiled prop material byte size overflow")?;
                        let metadata = props
                            .bytes
                            .checked_sub(decoded)
                            .ok_or("Compiled prop retained material size is inconsistent")?;
                        let extra = ready
                            .retained_scene_bytes()?
                            .checked_add(lighting.cpu_byte_len()?)
                            .and_then(|bytes| bytes.checked_add(metadata))
                            .ok_or("Baked surface retained working size overflow")?;
                        self.append_baked_prop_sample_guide(mesh, authored_models);
                        props.scene.append_prepared_filtered(
                            mesh,
                            &props.materials,
                            &self.baked_surfaces.options,
                            ready.preparation.draw_lod,
                            extra,
                            |prop| self.baked_prop_in_region(prop),
                        )?;
                    }
                    Ok(())
                })
        })();
        if let Err(error) = &result {
            self.baked_surfaces.requested = false;
            self.baked_surfaces.displayed = false;
            self.baked_surfaces.status = "unavailable";
            self.baked_surfaces.error = Some(baked_build::bounded_message(error));
            self.scene_serial += 1;
        }
        result
    }
}
