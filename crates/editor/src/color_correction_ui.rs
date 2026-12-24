use crate::present::Present;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use serde_json::Value;
use slint::ComponentHandle;

use crate::ColorCorrectionWindow;
use crate::path_picker::{Picker, Target};
use crate::runtime::{DocumentAccess, DocumentContinuation};
use crate::session::Session;

/// The table that the window shows.
#[derive(Default)]
struct Shown {
    identity: Cell<Option<u64>>,
    source: RefCell<String>,
}

pub struct Controller {
    pub window: ColorCorrectionWindow,
    shown: Rc<Shown>,
}

fn refresh(window: &ColorCorrectionWindow, shown: &Shown, session: &mut Session) {
    let report = session.color_correction_state();
    shown.identity.set(report["identity"].as_u64());
    window.set_loaded(shown.identity.get().is_some());
    let source = report["source"].as_str().unwrap_or_default();
    if *shown.source.borrow() != source {
        if window.get_source() == *shown.source.borrow() {
            window.set_source(source.into());
        } else {
            window.set_message(changed_while_not_loaded(source).into());
        }
        shown.source.replace(source.into());
    }
    window.set_preview_enabled(report["enabled"] == true);
    window.set_weight(weight_of(&report));
    window.set_issue(report["error"].as_str().unwrap_or_default().into());
}

fn changed_while_not_loaded(source: &str) -> String {
    if source.is_empty() {
        "The color table was removed meanwhile. Load to use the path you typed.".into()
    } else {
        format!("{source} was loaded meanwhile. Load to use the path you typed.")
    }
}

fn weight_of(report: &Value) -> f32 {
    report["weight"].as_f64().unwrap_or(1.0) as f32
}

fn callback(
    window: &slint::Weak<ColorCorrectionWindow>,
    target: &DocumentContinuation,
    shown: &Shown,
    body: impl FnOnce(&ColorCorrectionWindow, &mut Session) -> Result<(), String>,
) {
    let Some(window) = window.upgrade() else {
        return;
    };
    let result = target.upgrade().and_then(|access| {
        access.with_session(|session| {
            let result = body(&window, session);
            refresh(&window, shown, session);
            result
        })
    });
    window.set_message(result.err().unwrap_or_default().into());
}

impl Controller {
    pub fn new_with_access(access: &DocumentAccess) -> Result<Self, slint::PlatformError> {
        let target = access.downgrade();
        let window = ColorCorrectionWindow::new()?;
        let shown = Rc::new(Shown::default());
        window.on_load({
            let (window, target, shown) = (window.as_weak(), target.clone(), shown.clone());
            move || {
                callback(&window, &target, &shown, |window, session| {
                    let source = window.get_source();
                    session.load_color_correction(Path::new(source.as_str()))?;
                    shown.source.replace(source.into());
                    let loaded = session.color_correction_state();
                    let identity = loaded["identity"].as_u64();
                    session.set_color_correction(true, weight_of(&loaded), identity)?;
                    Ok(())
                })
            }
        });
        window.on_browse({
            let window = window.as_weak();
            move || {
                let Some(view) = window.upgrade() else {
                    return;
                };
                let window = window.clone();
                Picker {
                    title: "Choose a color table",
                    target: Target::File,
                    filter: Some(("Color table", "raw")),
                }
                .open(&view.get_source(), move |path| {
                    if let Some(window) = window.upgrade() {
                        window.set_source(path.to_string_lossy().into_owned().into());
                        window.invoke_load();
                    }
                });
            }
        });
        window.on_show_changed({
            let (window, target, shown) = (window.as_weak(), target.clone(), shown.clone());
            move || {
                callback(&window, &target, &shown, |window, session| {
                    let weight = weight_of(&session.color_correction_state());
                    let is_shown = window.get_preview_enabled();
                    session.set_color_correction(is_shown, weight, shown.identity.get())?;
                    Ok(())
                })
            }
        });
        window.on_weight_changed({
            let (window, target, shown) = (window.as_weak(), target.clone(), shown.clone());
            move || {
                callback(&window, &target, &shown, |window, session| {
                    let is_shown = session.color_correction_state()["enabled"] == true;
                    let weight = window.get_weight();
                    session.set_color_correction(is_shown, weight, shown.identity.get())?;
                    Ok(())
                })
            }
        });
        window.on_clear({
            let (window, target, shown) = (window.as_weak(), target.clone(), shown.clone());
            move || {
                callback(&window, &target, &shown, |_, session| {
                    session.clear_color_correction();
                    Ok(())
                })
            }
        });
        window.on_dismiss({
            let window = window.as_weak();
            move || {
                if let Some(window) = window.upgrade() {
                    let _ = window.hide();
                }
            }
        });
        Ok(Self { window, shown })
    }

    pub fn show(&self, session: &mut Session) -> Result<(), slint::PlatformError> {
        refresh(&self.window, &self.shown, session);
        self.window.set_message("".into());
        self.window.show_in_front()
    }

    pub fn follow(&self, session: &mut Session) {
        if self.window.window().is_visible() {
            refresh(&self.window, &self.shown, session);
        }
    }
}
