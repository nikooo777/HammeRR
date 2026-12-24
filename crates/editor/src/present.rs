use slint::{ComponentHandle, PlatformError, winit_030::WinitWindowAccessor};

use crate::ui::AssistiveWindow;

pub trait Present: ComponentHandle + Sized + 'static {
    fn show_in_front(&self) -> Result<(), PlatformError>;
}

impl<T: AssistiveWindow + 'static> Present for T {
    fn show_in_front(&self) -> Result<(), PlatformError> {
        let visible = self.window().is_visible();
        self.show()?;
        crate::ui::check_dialog_presses(self);
        if visible {
            self.window().with_winit_window(|window| {
                window.set_minimized(false);
                window.focus_window();
            });
        }
        Ok(())
    }
}
