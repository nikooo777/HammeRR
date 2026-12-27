use source_formats::gamefs::GameFs;
use std::{path::PathBuf, sync::Arc};

use native_runtime::{CaptureChannel, CleanupDisposition, ViewRequest};
use render::{Camera, LightingChannel, Projection};

use super::{Actor, Session, baked_build};
use crate::runtime::native_activity::{Client, Phase, Target};

pub struct NativeFrame {
    pub png: Vec<u8>,
    pub image: source_formats::vtf::RgbaImage,
}

pub(crate) struct NativeView {
    output: compiler::FileIdentity,
    build: u64,
    content: u64,
    camera: Camera,
    pub(crate) channel: LightingChannel,
    game: Arc<GameFs>,
    engine: Option<PathBuf>,
    steam: Option<PathBuf>,
    client: Option<Client>,
    pub(crate) control: Arc<compiler::Control>,
}

impl Session {
    pub(crate) fn begin_native_view(&mut self, actor: Actor) -> Result<NativeView, String> {
        let camera = self.camera();
        if camera.projection != Projection::Perspective {
            return Err("Select a Perspective view before rendering in CS:S".into());
        }
        camera.validate(16.0 / 9.0)?;
        self.compiled_launch_readiness()?;
        let compiled = self.compiled.as_ref().ok_or("Compile the map first")?;
        if compiled.content_epoch != self.content_epoch {
            return Err(
                "The mounted content changed. Compile again before rendering in CS:S".into(),
            );
        }
        let view = NativeView {
            output: compiled.output_identity.clone()?,
            build: compiled.lightmap_identity.token,
            content: self.content_epoch,
            camera,
            channel: self.view().lighting_channel,
            game: self.game.clone(),
            engine: self.native_capture.engine_root().map(PathBuf::from),
            steam: self.native_capture.steam_root().map(PathBuf::from),
            client: self.native_activity.clone(),
            control: Arc::new(compiler::Control::default()),
        };
        self.pending_view = Arc::downgrade(&view.control);
        self.log(
            actor,
            format!("rendering the {} camera view in CS:S", view.channel.name()),
        );
        Ok(view)
    }

    pub(crate) fn finish_native_view(
        &mut self,
        actor: Actor,
        request: &NativeView,
        result: Result<NativeFrame, String>,
    ) -> Result<NativeFrame, String> {
        if !self.pending_view.ptr_eq(&Arc::downgrade(&request.control)) {
            return Err("The CS:S view request is no longer current".into());
        }
        self.pending_view = Default::default();
        let result = result.and_then(|image| {
            request.check()?;
            self.compiled_launch_readiness()?;
            if self
                .compiled
                .as_ref()
                .map(|build| build.lightmap_identity.token)
                != Some(request.build)
                || request.content != self.content_epoch
                || request.camera != self.camera()
                || request.channel != self.view().lighting_channel
            {
                return Err(
                    "The build, content, camera or lighting channel changed. Render the view again"
                        .into(),
                );
            }
            Ok(image)
        });
        self.log(
            actor,
            match &result {
                Ok(_) => format!(
                    "rendered the {} camera view in CS:S",
                    request.channel.name()
                ),
                Err(error) => format!("CS:S render failed: {error}"),
            },
        );
        result
    }
}

impl NativeView {
    fn check(&self) -> Result<(), String> {
        if self.control.cancelled() {
            return Err("CS:S render cancelled".into());
        }
        Ok(())
    }

    pub(crate) fn render(&mut self) -> Result<NativeFrame, String> {
        self.check()?;
        let map_name = self
            .output
            .path()
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Invalid BSP name")?
            .to_owned();
        let bsp = baked_build::read_owned_bytes_controlled(&self.output, &self.control)?;
        let environment = Session::resolve_native_capture(
            &self.game,
            self.engine.as_deref(),
            self.steam.as_deref(),
        )?;
        let target = Target::capture(&environment)?;
        let mut permit = self
            .client
            .as_ref()
            .map(|client| client.reserve(Phase::View, Some(&target), None))
            .transpose()?;
        self.check()?;
        let request = ViewRequest {
            environment,
            bsp,
            map_name,
            channel: match self.channel {
                LightingChannel::Ldr => CaptureChannel::Ldr,
                LightingChannel::Hdr => CaptureChannel::Hdr,
            },
            position: self.camera.position.to_array(),
            pitch: -self.camera.pitch_degrees,
            yaw: self.camera.yaw_degrees,
            vertical_fov: self.camera.fov_y_degrees,
        };
        target.verify()?;
        if let Some(permit) = &mut permit {
            permit.started();
        }
        let result = native_runtime::render_view(request, self);
        if let Some(permit) = &mut permit {
            match &result {
                Err(failure) if failure.cleanup == CleanupDisposition::Unconfirmed => {
                    permit.failed_cleanup(&failure.to_string())
                }
                _ => permit.confirmed_clean(),
            }
        }
        let frame = result.map_err(|error| error.to_string())?;
        target.verify()?;
        let image = render::reference_images::decode_png(&frame.png)?.image;
        Ok(NativeFrame {
            png: frame.png,
            image,
        })
    }
}

impl native_runtime::CaptureObserver for NativeView {
    fn checkpoint(&mut self) -> std::io::Result<()> {
        self.check().map_err(std::io::Error::other)
    }

    fn sample_progress(&mut self, _: usize, _: usize) {}
}
