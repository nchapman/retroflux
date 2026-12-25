//! Session-thread access to a dedicated surface. No raw handle crosses threads.

use std::cell::{Cell, RefCell};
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

pub type Capture = (u32, u32, Vec<u8>);
pub(super) type RequestWindow = Box<dyn FnOnce() -> Option<NativeWindow>>;

/// Immutable UI snapshot for the session thread. Only changes to the menu,
/// notification or effects need to cross threads, never a borrowed core image.
#[derive(Clone, Default)]
pub struct NativeComposition {
    pub effects: Arc<[String]>,
    pub overlay: Option<Arc<NativeOverlay>>,
}

/// A top-down, premultiplied UNORM layer in physical window coordinates.
pub struct NativeOverlay {
    pub(super) rect: (u32, u32, u32, u32),
    pub(super) rgba: Vec<u8>,
}

impl NativeOverlay {
    pub fn new(rect: (u32, u32, u32, u32), rgba: Vec<u8>) -> Result<Self, String> {
        let (x, y, width, height) = rect;
        if width == 0
            || height == 0
            || x.checked_add(width).is_none()
            || y.checked_add(height).is_none()
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|n| n.checked_mul(4))
                != Some(rgba.len())
        {
            return Err("invalid native overlay bounds or byte count".into());
        }
        Ok(Self { rect, rgba })
    }
}

pub(super) fn shader(effect: &str) -> String {
    format!(
        "{}\n{effect}",
        include_str!("../../../retroflux-video/src/frame.wgsl")
    )
}

#[derive(Clone)]
pub struct NativeWindow {
    window: Arc<Window>,
    scale: Rc<Cell<Scale>>,
    composition: Rc<RefCell<NativeComposition>>,
    feedback: Rc<Cell<NativePresentation>>,
    #[cfg(feature = "test-composition")]
    pub(super) gl_probe: Option<Rc<std::sync::mpsc::Receiver<std::sync::mpsc::Sender<Capture>>>>,
    // Wayland forbids requesting zero geometry. Inject just the reported
    // size in tests, keeping real WSI surfaces, devices and submissions.
    #[cfg(test)]
    pub(super) suspended: Rc<Cell<bool>>,
}

/// Native video activity since the previous sample. A step may have
/// multiple refreshes, only a repeat, or no drawable surface.
#[derive(Default, Clone, Copy)]
pub struct NativePresentation {
    pub submissions: usize,
    pub draws: usize,
    pub last_call: Option<Instant>,
}

fn drawable_size((width, height): (u32, u32)) -> Option<(u32, u32)> {
    (width != 0 && height != 0).then_some((width, height))
}

impl NativeWindow {
    pub fn new(window: Arc<Window>, scale: Scale) -> Result<Self, String> {
        let target = Self {
            window,
            scale: Rc::new(Cell::new(scale)),
            composition: Rc::default(),
            feedback: Rc::default(),
            #[cfg(feature = "test-composition")]
            gl_probe: None,
            #[cfg(test)]
            suspended: Rc::default(),
        };
        target.handles()?;
        Ok(target)
    }

    /// Request individual composed GL backbuffers, independent of save previews.
    #[cfg(feature = "test-composition")]
    pub fn probe_gl(
        &mut self,
        requests: std::sync::mpsc::Receiver<std::sync::mpsc::Sender<Capture>>,
    ) {
        self.gl_probe = Some(Rc::new(requests));
    }

    pub(super) fn composition(&self) -> NativeComposition {
        self.composition.borrow().clone()
    }

    pub(super) fn update(&self, scale: Scale, composition: NativeComposition) {
        self.scale.set(scale);
        self.composition.replace(composition);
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

    pub(super) fn drawable_size(&self) -> Option<(u32, u32)> {
        #[cfg(test)]
        if self.suspended.get() {
            return drawable_size((0, 0));
        }
        drawable_size(self.window.inner_size().into())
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
        // Both backends validate frame dimensions. The video callback uses
        // the validated base dimensions for nonpositive core aspect ratios.
        let v = Viewport::fit(output, source, geometry, self.scale.get())
            .expect("nonempty native frame");
        (v.x, v.y, v.width, v.height)
    }

    // No pre_present_notify: on Wayland it schedules a compositor frame
    // callback to pace RedrawRequested. Core frames use the playback clock.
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

#[test]
#[ignore = "requires desktop GL and Vulkan on Wayland; run mise run hardware:check"]
fn native_wayland_negotiation_resize_and_duplicate_retirement() {
    use winit::event_loop::EventLoop;
    use winit::platform::wayland::EventLoopBuilderExtWayland;

    // winit permits only one event loop per process.
    let events = EventLoop::builder()
        .with_wayland()
        .with_any_thread(true)
        .build()
        .unwrap();
    let window = || {
        #[allow(deprecated, reason = "synchronous test on the Wayland thread")]
        let window = events
            .create_window(
                Window::default_attributes()
                    .with_inner_size(winit::dpi::LogicalSize::new(320, 240)),
            )
            .unwrap();
        NativeWindow::new(Arc::new(window), Scale::Fit).unwrap()
    };
    super::hardware::tests::suspended_wayland_frame(window());
    for (version, suspended) in [(1, false), (2, false), (2, true)] {
        let target = window();
        target.suspended.set(suspended);
        super::vulkan::tests::wayland_frame(version, &target.window, &target);
    }
}

#[test]
fn zero_extent_suspends_presentation_but_a_single_pixel_is_drawable() {
    for size in [(0, 0), (640, 0), (0, 480)] {
        assert_eq!(drawable_size(size), None);
    }
    for size in [(1, 1), (1, 480), (640, 1), (640, 480)] {
        assert_eq!(drawable_size(size), Some(size));
    }
}
