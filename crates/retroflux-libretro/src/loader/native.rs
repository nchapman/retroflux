//! Session-thread presentation to a dedicated Wayland or host-provided display.

use std::cell::{Cell, RefCell};
use std::ffi::{CString, c_void};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use ash::{Entry, Instance, khr, vk};
use raw_window_handle::{
    DisplayHandle, HandleError, RawDisplayHandle, RawWindowHandle, WindowHandle,
};
use retroflux_core::Geometry;
use retroflux_video::{Rotation, Scale};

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

pub(super) mod effect;

/// Host-owned window or display used by the session's Vulkan device.
///
/// # Safety
/// Implementors must keep native objects dedicated to this session and live
/// through surface destruction, and honor platform thread affinity (dispatch
/// synchronously if needed). `create` must return a fresh surface belonging to
/// the supplied instance, created with the default allocator. Ownership passes
/// to the loader, which destroys it before the instance. Never retain borrowed
/// Vulkan objects or destroy a successfully returned surface yourself.
pub unsafe trait HandheldSurface: Send + Sync {
    /// Required instance extensions, including `VK_KHR_surface`.
    fn extensions(&self) -> Vec<CString>;
    /// Physical drawable dimensions. A zero dimension suspends presentation.
    fn size(&self) -> (u32, u32);
    /// Schedule a new event-thread draw after a missed, possibly paused UI swap.
    fn request_redraw(&self) {}
    /// Create for this physical device (e.g. select a `VK_KHR_display` plane).
    /// The loader may try another GPU after an error or unsupported queue,
    /// destroying any previous surface before the next call.
    ///
    /// # Safety
    /// The instance must be live, created through this entry with the
    /// requested extensions enabled, and `gpu` must belong to it.
    unsafe fn create(
        &self,
        entry: &Entry,
        instance: &Instance,
        gpu: vk::PhysicalDevice,
    ) -> Result<vk::SurfaceKHR, String>;
}

/// Owned host window for session-thread presentation.
///
/// # Safety
/// EGL and Vulkan retain raw pointers beyond the borrow in `handles`.
/// Return the same paired display and surface on every successful call and
/// keep both live for session-thread use until this provider is dropped.
pub unsafe trait WaylandWindow {
    fn handles(&self) -> Result<(DisplayHandle<'_>, WindowHandle<'_>), HandleError>;
    /// Physical drawable dimensions. A zero dimension suspends presentation.
    fn size(&self) -> (u32, u32);
    fn request_redraw(&self);
}

#[derive(Clone)]
enum Display {
    Wayland(Arc<dyn WaylandWindow>),
    Handheld(Arc<dyn HandheldSurface>),
}

#[derive(Clone)]
pub struct NativeWindow {
    display: Display,
    scale: Rc<Cell<Scale>>,
    rotation: Rc<Cell<Rotation>>,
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
    /// A requested shader chain was replaced with plain presentation.
    pub effect_unavailable: bool,
    pub submissions: usize,
    pub draws: usize,
    pub last_call: Option<Instant>,
}

fn drawable_size((width, height): (u32, u32)) -> Option<(u32, u32)> {
    (width != 0 && height != 0).then_some((width, height))
}

impl NativeWindow {
    pub fn new(window: Arc<dyn WaylandWindow>, scale: Scale) -> Result<Self, String> {
        let target = Self::with_display(Display::Wayland(window), scale);
        target.handles()?;
        Ok(target)
    }

    pub(super) fn handheld(surface: Arc<dyn HandheldSurface>) -> Self {
        Self::with_display(Display::Handheld(surface), Scale::Fit)
    }

    fn with_display(display: Display, scale: Scale) -> Self {
        Self {
            display,
            scale: Rc::new(Cell::new(scale)),
            rotation: Rc::default(),
            composition: Rc::default(),
            feedback: Rc::default(),
            #[cfg(feature = "test-composition")]
            gl_probe: None,
            #[cfg(test)]
            suspended: Rc::default(),
        }
    }

    pub(super) fn handheld_surface(&self) -> Option<&dyn HandheldSurface> {
        match &self.display {
            Display::Wayland(_) => None,
            Display::Handheld(surface) => Some(surface.as_ref()),
        }
    }

    pub(super) fn vulkan_extensions(&self) -> Result<Vec<CString>, String> {
        let Some(surface) = self.handheld_surface() else {
            return Ok(vec![
                khr::surface::NAME.into(),
                khr::wayland_surface::NAME.into(),
            ]);
        };
        let names = surface.extensions();
        if !names
            .iter()
            .any(|name| name.as_c_str() == khr::surface::NAME)
        {
            return Err("handheld display requires VK_KHR_surface".into());
        }
        Ok(names)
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
        let (display, window) = match &self.display {
            Display::Wayland(window) => window.handles().map_err(|e| e.to_string())?,
            Display::Handheld(_) => return Err("native GL requires Wayland".into()),
        };
        match (display.as_raw(), window.as_raw()) {
            (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) => {
                Ok((display.display.as_ptr(), window.surface.as_ptr()))
            }
            _ => Err("native presentation requires Wayland".into()),
        }
    }

    pub(super) fn request_redraw(&self) {
        match &self.display {
            Display::Wayland(window) => window.request_redraw(),
            Display::Handheld(surface) => surface.request_redraw(),
        }
    }

    pub(super) fn drawable_size(&self) -> Option<(u32, u32)> {
        #[cfg(test)]
        if self.suspended.get() {
            return drawable_size((0, 0));
        }
        drawable_size(match &self.display {
            Display::Wayland(window) => window.size(),
            Display::Handheld(surface) => surface.size(),
        })
    }

    pub(super) fn set_rotation(&self, turns: u32) -> bool {
        let rotation = Rotation::new(turns);
        self.rotation.replace(rotation) != rotation
    }

    pub(super) fn rotation(&self) -> Rotation {
        self.rotation.get()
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
        let v = self
            .rotation()
            .fit(output, source, geometry, self.scale.get())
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

    pub(super) fn reject_effect(&self) {
        // More refreshes may follow before the worker samples feedback.
        self.composition.borrow_mut().effects = Arc::default();
        let mut feedback = self.feedback.get();
        feedback.effect_unavailable = true;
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

#[cfg(test)]
// SAFETY: the test window owns the Wayland surface and its display connection.
unsafe impl WaylandWindow for winit::window::Window {
    fn handles(&self) -> Result<(DisplayHandle<'_>, WindowHandle<'_>), HandleError> {
        use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
        Ok((self.display_handle()?, self.window_handle()?))
    }

    fn size(&self) -> (u32, u32) {
        self.inner_size().into()
    }

    fn request_redraw(&self) {
        self.request_redraw();
    }
}

#[test]
#[ignore = "requires desktop GL and Vulkan on Wayland; run mise run hardware:check"]
fn native_wayland_negotiation_resize_and_duplicate_retirement() {
    use winit::event_loop::EventLoop;
    use winit::platform::wayland::EventLoopBuilderExtWayland;
    use winit::window::Window;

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
        let window = Arc::new(window);
        let target = NativeWindow::new(window.clone(), Scale::Fit).unwrap();
        (window, target)
    };
    super::hardware::tests::suspended_wayland_frame(window().1);
    for (version, suspended) in [(1, false), (2, false), (2, true)] {
        let (window, target) = window();
        target.suspended.set(suspended);
        super::vulkan::tests::wayland_frame(version, &window, &target);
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
