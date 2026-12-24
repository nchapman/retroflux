//! Session-thread access to a dedicated surface. No raw handle crosses threads.

use std::cell::Cell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use retroflux_core::Geometry;
use retroflux_video::{Scale, Viewport};
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;

#[derive(Clone)]
pub struct NativeWindow {
    window: Arc<Window>,
    scale: Scale,
    feedback: Rc<Cell<NativePresentation>>,
}

/// Native video activity since the previous sample. A step may have
/// multiple refreshes, only a repeat, or no drawable surface.
#[derive(Default, Clone, Copy)]
pub struct NativePresentation {
    pub submissions: usize,
    pub draws: usize,
    pub last_call: Option<Instant>,
}

impl NativeWindow {
    pub fn new(window: Arc<Window>, scale: Scale) -> Result<Self, String> {
        let target = Self {
            window,
            scale,
            feedback: Rc::default(),
        };
        target.handles()?;
        Ok(target)
    }

    pub(super) fn handles(&self) -> Result<(*mut c_void, *mut c_void), String> {
        let display = self.window.display_handle().map_err(|e| e.to_string())?;
        let window = self.window.window_handle().map_err(|e| e.to_string())?;
        match (display.as_raw(), window.as_raw()) {
            (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) => {
                Ok((display.display.as_ptr(), window.surface.as_ptr()))
            }
            _ => Err("native presentation requires Wayland".into()),
        }
    }

    pub(super) fn size(&self) -> (u32, u32) {
        let size = self.window.inner_size();
        (size.width.max(1), size.height.max(1))
    }

    pub(super) fn viewport(
        &self,
        output: (u32, u32),
        source: (u32, u32),
        aspect: Option<f32>,
    ) -> (u32, u32, u32, u32) {
        let geometry = Geometry {
            width: source.0,
            height: source.1,
            aspect_ratio: aspect,
        };
        let v = Viewport::fit(output, source, geometry, self.scale).expect("nonempty native frame");
        (v.x, v.y, v.width, v.height)
    }

    // No pre_present_notify: on Wayland it schedules a compositor frame
    // callback to pace RedrawRequested. Native video has no redraw consumer.
    pub(super) fn presented(&self, call: Instant) {
        let mut feedback = self.feedback.get();
        feedback.draws += 1;
        feedback.last_call = Some(call);
        self.feedback.set(feedback);
    }

    pub(super) fn submitted(&self) {
        let mut feedback = self.feedback.get();
        feedback.submissions += 1;
        self.feedback.set(feedback);
    }

    pub(super) fn take_feedback(&self) -> NativePresentation {
        self.feedback.take()
    }
}
