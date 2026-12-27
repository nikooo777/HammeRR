use super::Session;
use render::ViewOptions;

#[derive(Default)]
pub struct ViewUpdate<'a> {
    pub instance_contents: Option<bool>,
    pub lighting_preview: Option<bool>,
    pub lighting_channel: Option<&'a str>,
    pub lighting_sky_ambient: Option<bool>,
    pub lighting_quality: Option<&'a str>,
    pub lighting_exposure_ev: Option<f64>,
    pub material_animation_time: Option<f64>,
    pub fx_entity_index: Option<u16>,
    pub fx_updates: Option<u8>,
    pub fx_jitter: Option<i8>,
    pub fx_warp: Option<(&'a str, f64)>,
    pub fx_age_ms: Option<u8>,
    pub particle_preview: Option<&'a str>,
    pub particle_time: Option<f64>,
    pub scene_display: Option<&'a str>,
    pub scene_exposure_ev: Option<f64>,
    pub normal_maps: Option<bool>,
    pub surface_shading: Option<bool>,
    pub surface: Option<&'a str>,
    pub smoothing_group: Option<u32>,
    pub tool_textures: Option<bool>,
    pub leak_path: Option<bool>,
    pub sky_preview: Option<bool>,
    pub sky3d_preview: Option<bool>,
    pub rope_preview: Option<bool>,
    pub selection_outlines: Option<bool>,
    pub selection_tint: Option<bool>,
    pub entity_images: Option<bool>,
    pub additive_sprite_guides: Option<bool>,
    pub entity_model_guides: Option<bool>,
    pub authored_models: Option<bool>,
    pub sprite_resources: Option<bool>,
    pub entity_helpers: Option<bool>,
    pub selection_bounds: Option<bool>,
    pub sky_channel: Option<&'a str>,
    pub sky_exposure_ev: Option<f64>,
}

impl Session {
    pub fn flat_surface(&self) -> render::SurfaceView {
        self.flat_surface
    }

    pub fn set_flat_surface(&mut self, surface: render::SurfaceView) {
        if self.flat_surface != surface {
            self.flat_surface = surface;
            self.view_serial += 1;
        }
    }

    pub fn viewport_surface(&self, camera: &render::Camera) -> render::SurfaceView {
        if camera.projection == render::Projection::Perspective {
            self.view.surface
        } else {
            self.flat_surface
        }
    }

    pub fn material_playing(&self) -> bool {
        self.material_clock.is_some()
    }

    pub fn advance_material_time(&mut self) {
        let Some((start, initial)) = self.material_clock else {
            return;
        };
        let elapsed = initial + start.elapsed().as_secs_f32();
        let end = render::MAX_MATERIAL_TIME_SECONDS as f32;
        self.view.material_animation_time = elapsed.min(end);
        if elapsed >= end {
            self.material_clock = None;
            self.view_serial += 1;
        }
    }

    pub fn pause_material_playback(&mut self) {
        self.advance_material_time();
        if self.material_clock.take().is_some() {
            self.view_serial += 1;
        }
    }

    pub fn apply_view_update(
        &mut self,
        update: ViewUpdate<'_>,
        play: Option<bool>,
    ) -> Result<(), String> {
        self.advance_material_time();
        let seek = update.material_animation_time.is_some();
        let chooses_tint = update.selection_tint.is_some();
        let tint_choices = self.tint_choices;
        let view = self.resolve_view_update(update)?;
        if play == Some(true) {
            if view.surface != render::SurfaceView::Textured {
                return Err("Select Textured to play material animation".into());
            }
            if view.material_animation_time >= render::MAX_MATERIAL_TIME_SECONDS as f32 {
                return Err(format!(
                    "Set Material time below {} seconds to play",
                    render::MAX_MATERIAL_TIME_SECONDS
                ));
            }
        }
        self.set_view(view)?;
        if chooses_tint {
            self.tint_choices = tint_choices + 1;
        }
        if play == Some(true) && (seek || !self.material_playing()) {
            self.material_clock = Some((std::time::Instant::now(), view.material_animation_time));
            self.view_serial += 1;
        } else if (play == Some(false) || (seek && play.is_none()))
            && self.material_clock.take().is_some()
        {
            self.view_serial += 1;
        }
        Ok(())
    }

    pub fn render_scene_key(&self, view: ViewOptions) -> render::SceneKey {
        self.render_scene_key_for_camera(view, &self.camera())
    }

    pub fn render_scene_key_for_camera(
        &self,
        view: ViewOptions,
        camera: &render::Camera,
    ) -> render::SceneKey {
        let mut key = self.scene_key(view, self.scene_serial());
        if view.instance_contents && !view.tool_textures {
            key.instance_sky = view.sky_for_camera(camera);
        }
        key
    }

    pub fn object_pick_key(&self) -> (render::SceneKey, u64) {
        let mut view = self.view();
        view.selection_tint = false;
        (self.scene_key(view, self.scene_serial), self.view_serial)
    }

    fn scene_key(&self, view: ViewOptions, serial: u64) -> render::SceneKey {
        let mut key = view.scene_key(serial);
        key.instance_contents_serial = self.instance_contents_serial();
        key.reference_images_serial = self.reference_images_serial();
        key.rope_preview_serial = self.rope_preview_serial();
        key.model_animation = self.model_animation.frame_key();
        if view.particle_preview != render::particle_preview::Scope::Off {
            key.particle_preview_serial = self.particles.assets;
            if self.may_animate_particle_models(self.render_document(), view) {
                key.particle_model_time = Some(view.particle_time.to_bits());
            }
        }
        key
    }

    pub fn normal_map_preview_state(&mut self) -> serde_json::Value {
        let report = self.build_scene_for_view(self.view()).normal_maps;
        serde_json::json!({"enabled":self.view().normal_maps,"summary":report.summary(),"report":report,"limits":render::normal_maps::limits()})
    }

    pub fn resolve_view_update(&self, update: ViewUpdate<'_>) -> Result<ViewOptions, String> {
        self.resolve_view_update_for_render(update, &self.camera())
    }

    pub fn resolve_view_update_for_render(
        &self,
        update: ViewUpdate<'_>,
        camera: &render::Camera,
    ) -> Result<ViewOptions, String> {
        let mut view = self.surface_view_options(
            update.surface.map(render::SurfaceView::parse).transpose()?,
            update.smoothing_group,
        )?;
        view.scene_display = self.scene_display_options(
            view.scene_display,
            update.scene_display,
            update.scene_exposure_ev,
        )?;
        if let Some(value) = update.instance_contents {
            view.instance_contents = value;
        }
        if let Some(value) = update.normal_maps {
            view.normal_maps = value;
        }
        if let Some(value) = update.surface_shading {
            view.surface_shading = value;
        }
        if let Some(value) = update.tool_textures {
            view.tool_textures = value;
        }
        if let Some(value) = update.leak_path {
            view.leak_path = value;
        }
        if let Some(value) = update.sky_preview {
            view.sky_preview = value;
        }
        if let Some(value) = update.sky3d_preview {
            view.sky3d_preview = value;
        }
        if let Some(value) = update.rope_preview {
            view.rope_preview = value;
        }
        if let Some(value) = update.selection_tint {
            view.selection_tint = value;
        }
        if let Some(value) = update.selection_outlines {
            view.selection_outlines = value;
        }
        if let Some(value) = update.entity_images {
            view.entity_images = value;
            if update.sprite_resources.is_none() {
                view.sprite_resources = value;
            }
        }
        if let Some(value) = update.authored_models {
            view.authored_models = value;
        }
        if let Some(value) = update.sprite_resources {
            view.sprite_resources = value;
        }
        if let Some(value) = update.entity_helpers {
            view.entity_helpers = value;
        }
        if let Some(value) = update.selection_bounds {
            view.selection_bounds = value;
        }
        if let Some(value) = update.additive_sprite_guides {
            view.additive_sprite_guides = value;
        }
        if let Some(value) = update.entity_model_guides {
            view.entity_model_guides = value;
        }
        if let Some(value) = update.lighting_preview {
            view.lighting_preview = value;
        }
        if let Some(value) = update.lighting_channel {
            view.lighting_channel = render::LightingChannel::parse(value)?;
        }
        if let Some(value) = update.lighting_sky_ambient {
            view.lighting_sky_ambient = value;
        }
        if let Some(value) = update.lighting_quality {
            view.lighting_quality = render::lighting::Quality::parse(value)?;
        }
        if let Some(value) = update.lighting_exposure_ev {
            if !value.is_finite() || !(-8.0..=8.0).contains(&value) {
                return Err("Lighting exposure must be finite and between -8 and 8 EV".into());
            }
            view.lighting_exposure_ev = value as f32;
        }
        if let Some(value) = update.material_animation_time {
            view.material_animation_time = render::checked_material_animation_time(value)?;
        }
        if let Some(value) = update.fx_entity_index {
            view.fx_entity_index = value;
        }
        if let Some(value) = update.fx_updates {
            view.fx_updates = value;
        }
        if let Some(value) = update.fx_jitter {
            view.fx_jitter = value;
        }
        if let Some((kind, value)) = update.fx_warp {
            view.fx_shape.warp = render::models::FxWarp::ALL
                .into_iter()
                .find_map(|(warp, _)| (warp.name() == kind).then_some(warp))
                .ok_or_else(|| format!("Unknown FX warp {kind:?}"))?;
            view.fx_shape.value = value;
        }
        if let Some(value) = update.fx_age_ms {
            view.fx_shape.age_ms = value;
        }
        if let Some(value) = update.particle_preview {
            view.particle_preview = render::particle_preview::Scope::parse(value)?;
        }
        if let Some(value) = update.particle_time {
            view.particle_time = render::particle_preview::checked_time(value)?;
        }
        if view.lighting_preview
            && view.normal_maps
            && view.lighting_quality == render::lighting::Quality::Fast
        {
            return Err(
                "Fast quality does not support normal maps; choose Detail or turn off Normal maps"
                    .into(),
            );
        }
        let view = self.sky_preview_options_for_render(
            view,
            update.sky_channel,
            update.sky_exposure_ev,
            camera,
        )?;
        self.validate_view_update(view, camera)?;
        Ok(view)
    }
}
