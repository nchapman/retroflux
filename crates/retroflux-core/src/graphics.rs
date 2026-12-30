//! Device-independent registration and lifetime boundary for direct renderers.
//!
//! A registration pairs the backend's concrete context with a renderer and
//! the machine's picture type. Only the host-facing, per-frame boundary is
//! type erased. Individual graphics commands never pass through this module.

use std::any::Any;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::PixelFormat;

pub type GraphicsError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlRequirements {
    pub major: u8,
    pub minor: u8,
    pub depth: bool,
    pub stencil: bool,
    pub bottom_left: bool,
}

impl GlRequirements {
    /// OpenGL Core with a bottom-left origin and no depth/stencil attachment.
    pub const fn core(major: u8, minor: u8) -> Self {
        Self {
            major,
            minor,
            depth: false,
            stencil: false,
            bottom_left: true,
        }
    }
}

/// Minimum embedded GL version. Desktop GL is a different API family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GlesVersion {
    Es20,
    Es30,
    Es31,
    Es32,
}

impl GlesVersion {
    pub const fn numbers(self) -> (u8, u8) {
        match self {
            Self::Es20 => (2, 0),
            Self::Es30 => (3, 0),
            Self::Es31 => (3, 1),
            Self::Es32 => (3, 2),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlesRequirements {
    pub version: GlesVersion,
    pub depth: bool,
    /// A stencil request implies depth as well.
    pub stencil: bool,
    pub bottom_left: bool,
}

impl GlesRequirements {
    pub const fn new(version: GlesVersion) -> Self {
        Self {
            version,
            depth: false,
            stencil: false,
            bottom_left: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VkRequirements {
    /// Require compute commands on the same queue used for graphics.
    pub compute: bool,
}

impl VkRequirements {
    pub const GRAPHICS: Self = Self { compute: false };
    pub const GRAPHICS_COMPUTE: Self = Self { compute: true };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Api {
    Gl(GlRequirements),
    Gles(GlesRequirements),
    /// Vulkan 1.1 graphics queue. No optional extensions or features assumed.
    Vulkan(VkRequirements),
}

/// Implemented by the device bindings. The target borrows this generation.
pub trait Backend: 'static {
    type Requirements: Copy;
    type Frame<'a>;
    fn api(requirements: Self::Requirements) -> Api;
    fn frame(&self, extent: (u32, u32), invalidated: bool) -> Self::Frame<'_>;
}

/// One renderer per device generation. `P` is the machine's own picture type;
/// it is borrowed only while drawing and need not be copied or serialized.
pub trait Renderer<B: Backend, P: 'static>: Sized + 'static {
    const REQUIREMENTS: B::Requirements;
    /// The device is ready. Clean up partial allocations on failure.
    fn create(context: &B) -> Result<Self, GraphicsError>;
    fn render(&mut self, frame: B::Frame<'_>, picture: &P) -> Result<(), GraphicsError>;
    /// Called with a live context on controlled destruction only. After loss,
    /// `Self` is simply dropped: never call the driver unconditionally in Drop.
    fn destroy(self, _context: &B) {}
}

/// A software sink need not provide a device. A successful hardware selection
/// is fixed for a load; a changed generation invalidates the previous picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Pixels,
    Hardware,
}

fn unique() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("graphics identity space exhausted")
}

/// Opaque load identity. A host reused for another session must rebind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(usize);

impl SessionId {
    pub fn new() -> Self {
        Self(unique())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

/// A fresh identity even if the driver recycles the same native handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation(usize);

impl Generation {
    pub fn new() -> Self {
        Self(unique())
    }
}

impl Default for Generation {
    fn default() -> Self {
        Self::new()
    }
}

/// One synchronous, owner-thread visit to the live renderer and its context.
/// Hosts forward this to [`Driver::work`] without acquiring a display target.
pub type RendererWork<'a> =
    dyn FnMut(Generation, &mut dyn Any, &dyn Any) -> Result<(), GraphicsError> + 'a;

/// Host half of the frame transaction. Never publish in `render`: the guest
/// or an observer can still fail after drawing. Keep the context alive until
/// the renderer is destroyed, independently of the borrowed session services.
pub trait Graphics {
    /// Called before input. Return `None` only when declining hardware before
    /// committing to it. Return an error for a failed or lost binding.
    fn prepare(
        &mut self,
        session: SessionId,
        video: Video,
        extent: (u32, u32),
    ) -> Result<Option<Generation>, GraphicsError>;
    /// Invoke once with the context current. Submitted work is not rolled back by discard.
    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError>;
    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError>;
    fn finish(&mut self) -> Result<(), GraphicsError>;
    fn discard(&mut self);
}

type Create = fn(&dyn Any) -> Result<Box<dyn Instance>, GraphicsError>;

/// A registration is constructed at compile time, without probing a device.
#[derive(Clone, Copy)]
struct Registration {
    api: fn() -> Api,
    create: Create,
}

// Desktop GL, Vulkan and one renderer per GLES minimum.
const MAX_RENDERERS: usize = 6;

/// Output declaration shared by native sessions and exported cores.
#[derive(Clone, Copy)]
pub struct Video {
    implementations: [Option<Registration>; MAX_RENDERERS],
    pixels: Option<PixelFormat>,
}

impl Video {
    /// Existing software-only cores choose their format at submission/export.
    pub const SOFTWARE: Self = Self {
        implementations: [None; MAX_RENDERERS],
        pixels: None,
    };

    /// Software-only output with a fixed format for both native and exported sessions.
    pub const fn software(format: PixelFormat) -> Self {
        Self {
            pixels: Some(format),
            ..Self::SOFTWARE
        }
    }

    pub const fn hardware(self) -> bool {
        self.implementations[0].is_some()
    }
    /// Declared software format, including the fallback for a hardware-enabled core.
    pub const fn pixels(self) -> Option<PixelFormat> {
        self.pixels
    }
    /// Backend requirements are supplied by generic code, not evaluated
    /// during const registration. Reject ambiguous dispatch before probing.
    pub fn validate(self) -> Result<(), GraphicsError> {
        let mut seen = [false; MAX_RENDERERS];
        for api in self.apis() {
            let index = match api {
                Api::Gl(_) => 0,
                Api::Vulkan(_) => 1,
                Api::Gles(req) => 2 + req.version as usize,
            };
            if std::mem::replace(&mut seen[index], true) {
                return Err(format!("duplicate video renderer: {api:?}").into());
            }
        }
        Ok(())
    }

    pub fn apis(self) -> impl Iterator<Item = Api> {
        self.implementations
            .into_iter()
            .flatten()
            .map(|r| (r.api)())
    }
}

/// Ordered implementations for a single borrowed picture type.
pub struct Renderers<P> {
    video: Video,
    picture: PhantomData<fn(&P)>,
}

impl<P: 'static> Renderers<P> {
    pub const fn new() -> Self {
        Self {
            video: Video::SOFTWARE,
            picture: PhantomData,
        }
    }

    /// Register in preference order: one GL Core, one Vulkan and up to
    /// one GLES implementation per minimum version.
    pub const fn with<B: Backend, R: Renderer<B, P>>(mut self) -> Self {
        let mut index = 0;
        while index < MAX_RENDERERS && self.video.implementations[index].is_some() {
            index += 1;
        }
        assert!(index < MAX_RENDERERS, "too many renderers");
        self.video.implementations[index] = Some(Registration {
            api: || B::api(R::REQUIREMENTS),
            create: |context| {
                let context = context
                    .downcast_ref::<B>()
                    .ok_or("renderer backend mismatch")?;
                Ok(Box::new(Typed::<B, P, R>(R::create(context)?, PhantomData)))
            },
        });
        self
    }

    pub const fn or_pixels(mut self, format: PixelFormat) -> Self {
        self.video.pixels = Some(format);
        self
    }

    pub const fn video(&self) -> Video {
        self.video
    }
}

impl<P: 'static> Default for Renderers<P> {
    fn default() -> Self {
        Self::new()
    }
}

trait Instance {
    fn renderer(&mut self) -> &mut dyn Any;
    fn render(
        &mut self,
        context: &dyn Any,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError>;
    fn destroy(self: Box<Self>, context: &dyn Any);
}

struct Typed<B, P, R>(R, PhantomData<fn(&B, &P)>);

impl<B: Backend, P: 'static, R: Renderer<B, P>> Instance for Typed<B, P, R> {
    fn renderer(&mut self) -> &mut dyn Any {
        &mut self.0
    }
    fn render(
        &mut self,
        context: &dyn Any,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        let context = context.downcast_ref::<B>().expect("paired at creation");
        let picture = picture
            .downcast_ref::<P>()
            .ok_or("renderer picture type mismatch")?;
        self.0.render(context.frame(extent, invalidated), picture)
    }
    fn destroy(self: Box<Self>, context: &dyn Any) {
        self.0
            .destroy(context.downcast_ref::<B>().expect("paired at creation"));
    }
}

/// A host-owned, thread-local renderer. Call `destroy` while the original
/// context is valid. Dropping without `destroy` is reserved for context loss.
pub struct Driver<B> {
    renderer: Box<dyn Instance>,
    context: B,
    generation: Generation,
}

impl<B: Backend> Driver<B> {
    pub fn create(video: Video, context: B, api: Api) -> Result<Self, GraphicsError> {
        video.validate()?;
        let registration = video
            .implementations
            .into_iter()
            .flatten()
            .find(|r| (r.api)() == api)
            .ok_or("no renderer registered for this API")?;
        Ok(Self {
            renderer: (registration.create)(&context)?,
            context,
            generation: Generation::new(),
        })
    }
    pub fn context(&self) -> &B {
        &self.context
    }
    pub fn context_mut(&mut self) -> &mut B {
        &mut self.context
    }
    pub fn generation(&self) -> Generation {
        self.generation
    }
    /// Borrow the same renderer that will later draw the display image.
    pub fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        work(self.generation, self.renderer.renderer(), &self.context)
    }
    pub fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        self.renderer
            .render(&self.context, picture, extent, invalidated)
    }
    /// Retire all work, including independent submissions, before calling.
    /// If the host cannot establish retirement, abandon the driver instead.
    pub fn destroy(self) {
        self.renderer.destroy(&self.context);
    }
}
