use std::sync::Arc;

use retroflux_libretro::{NativeWindow, WaylandWindow};
use retroflux_video::Scale;
use winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use winit::window::Window;

struct Wayland(Arc<Window>);

// SAFETY: both handles come from the same winit window, retained by the
// adapter for the entire lifetime of the worker's EGL or Vulkan surface.
#[allow(unsafe_code)]
unsafe impl WaylandWindow for Wayland {
    fn handles(&self) -> Result<(DisplayHandle<'_>, WindowHandle<'_>), HandleError> {
        Ok((self.0.display_handle()?, self.0.window_handle()?))
    }

    fn size(&self) -> (u32, u32) {
        self.0.inner_size().into()
    }

    fn request_redraw(&self) {
        self.0.request_redraw();
    }
}

pub fn native_window(window: Arc<Window>) -> Result<NativeWindow, String> {
    NativeWindow::new(Arc::new(Wayland(window)), Scale::Fit)
}
