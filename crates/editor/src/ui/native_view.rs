use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use slint::ComponentHandle;
use source_formats::vtf::RgbaImage;

use super::{SharedUi, materials::pixels_image};
use crate::present::Present;
use crate::runtime::{
    DocumentAccess, DocumentContinuation, NativeViewCancellation, NativeViewSubmission,
};
use crate::{Actor, NativeViewWindow};

struct Job {
    identity: Arc<()>,
    _cancellation: NativeViewCancellation,
}

fn clear(window: &NativeViewWindow) {
    window.set_picture(slint::Image::default());
    window.set_has_picture(false);
    window.set_status("".into());
    window.set_error("".into());
}

fn render(submission: NativeViewSubmission) -> Result<RgbaImage, String> {
    Ok(submission.run()?.image)
}

fn start(window: &NativeViewWindow, target: &DocumentContinuation) -> Result<Job, String> {
    let submission = target
        .upgrade()?
        .with_shared(|session| NativeViewSubmission::begin(session, Actor::User))?;
    let channel = if submission.channel() == render::LightingChannel::Hdr {
        "HDR"
    } else {
        "LDR"
    };
    let job = Job {
        identity: Arc::new(()),
        _cancellation: submission.cancellation(),
    };
    let current = Arc::downgrade(&job.identity);
    let viewer = window.as_weak();
    std::thread::Builder::new()
        .name("native-view".into())
        .spawn(move || {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(submission)))
                    .unwrap_or_else(|_| Err("The CS:S render worker stopped unexpectedly".into()));
            let _ = viewer.upgrade_in_event_loop(move |window| {
                if current.upgrade().is_none() {
                    return;
                }
                window.invoke_release_render();
                match result {
                    Ok(image) => {
                        window.set_picture(pixels_image(&image.pixels, image.width, image.height));
                        window.set_has_picture(true);
                        window.set_status(
                            format!("{} × {} · {channel}", image.width, image.height).into(),
                        );
                    }
                    Err(error) => {
                        window.set_status("Render failed".into());
                        window.set_error(error.into());
                    }
                }
            });
        })
        .map_err(|error| format!("Could not start the CS:S render worker. {error}"))?;
    window.set_busy(true);
    window.set_status(format!("Rendering · {channel}").into());
    Ok(job)
}

fn create(access: &DocumentAccess) -> Result<NativeViewWindow, slint::PlatformError> {
    let window = NativeViewWindow::new()?;
    let job = Rc::new(RefCell::new(None));
    window.on_render_view({
        let (window, target, job) = (window.as_weak(), access.downgrade(), job.clone());
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if job.borrow().is_some() || !window.window().is_visible() {
                return;
            }
            clear(&window);
            match start(&window, &target) {
                Ok(started) => *job.borrow_mut() = Some(started),
                Err(error) => window.set_error(error.into()),
            }
        }
    });
    window.on_release_render({
        let window = window.as_weak();
        move || {
            job.borrow_mut().take();
            if let Some(window) = window.upgrade() {
                window.set_busy(false);
            }
        }
    });
    window.on_close_dialog({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                window.invoke_release_render();
                clear(&window);
                if let Err(error) = window.hide() {
                    window.set_error(error.to_string().into());
                }
            }
        }
    });
    window.window().on_close_requested({
        let window = window.as_weak();
        move || {
            if let Some(window) = window.upgrade() {
                window.invoke_close_dialog();
            }
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    Ok(window)
}

pub(super) fn show(ui: &SharedUi) -> Result<(), slint::PlatformError> {
    let window = {
        let mut ui = ui.borrow_mut();
        match &ui.native_view {
            Some(window) => window.clone_strong(),
            None => {
                let window = create(&ui.document_access())?;
                ui.native_view = Some(window.clone_strong());
                window
            }
        }
    };
    window.show_in_front()
}
