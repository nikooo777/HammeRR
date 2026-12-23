use slint::{ComponentHandle, PlatformError, winit_030::WinitWindowAccessor};

pub trait Present: ComponentHandle {
    fn show_in_front(&self) -> Result<(), PlatformError> {
        let visible = self.window().is_visible();
        self.show()?;
        if visible {
            self.window().with_winit_window(|window| {
                window.set_minimized(false);
                window.focus_window();
            });
        }
        Ok(())
    }
}

impl<T: ComponentHandle> Present for T {}
