use std::error::Error;
use std::sync::Arc;

use retroflux_core::Geometry;
use wgpu::CurrentSurfaceTexture;

use crate::surface::{Failure, Rebuild, Recovery};
use crate::{Scale, SoftwareVideo, Upload, Viewport};

mod image;
use crate::notification;
mod shader;
#[cfg(feature = "slang")]
mod slang;

use image::{Image, render_pass};
pub use shader::{PassSize, ShaderPass};

#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// A window surface and its most recent software or GPU frame.
pub struct Presenter {
    target: Target,
    renderer: Renderer,
    scale: Scale,
}

enum Target {
    Window(Box<Window>),
    Texture(wgpu::Texture),
}

struct Window {
    surface: Option<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    source: Option<Arc<dyn wgpu::DisplayAndWindowHandle>>,
    lost: Arc<std::sync::OnceLock<String>>,
    recovery: Recovery,
}

struct Drawable {
    view: wgpu::TextureView,
    window: Option<(wgpu::SurfaceTexture, bool)>,
}

fn window_image(
    texture: CurrentSurfaceTexture,
) -> std::result::Result<(wgpu::SurfaceTexture, bool), (Failure, String)> {
    match texture {
        CurrentSurfaceTexture::Success(output) => Ok((output, false)),
        CurrentSurfaceTexture::Suboptimal(output) => Ok((output, true)),
        CurrentSurfaceTexture::Outdated => Err((Failure::Outdated, String::new())),
        CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => {
            Err((Failure::Busy, String::new()))
        }
        CurrentSurfaceTexture::Lost => Err((Failure::Lost, "lost GPU window surface".into())),
        CurrentSurfaceTexture::Validation => {
            Err((Failure::Fatal, "invalid GPU window surface".into()))
        }
    }
}

fn acquire_image(
    renderer: &Renderer,
    config: &mut wgpu::SurfaceConfiguration,
    size: (u32, u32),
    work: Rebuild,
    configure: impl FnOnce(&wgpu::SurfaceConfiguration),
    acquire: impl FnOnce() -> CurrentSurfaceTexture,
) -> std::result::Result<(wgpu::SurfaceTexture, bool), (Failure, String)> {
    if work == Rebuild::None && (config.width, config.height) == size {
        return window_image(acquire());
    }
    renderer
        .check_size(size)
        .map_err(|e| (Failure::Fatal, e.to_string()))?;
    let mut next = config.clone();
    (next.width, next.height) = size;
    let device = &renderer.device;
    // Unlike acquisition, configure reports even a lost surface through
    // device error scopes, without a reliable retry classification.
    let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    configure(&next);
    // Pop every scope in reverse order even if the first one caught an error.
    if let Some(error) = pollster::block_on(validation.pop())
        .or(pollster::block_on(internal.pop()))
        .or(pollster::block_on(allocation.pop()))
    {
        return Err((
            Failure::Fatal,
            format!("GPU surface configuration failed: {error}"),
        ));
    }
    *config = next;
    window_image(acquire())
}

impl Window {
    fn replace(&mut self) -> Result<()> {
        let source = self
            .source
            .clone()
            .ok_or("cannot recreate this GPU window surface")?;
        // Some platforms allow only one live surface per native window.
        drop(self.surface.take());
        let surface = self.instance.create_surface(source)?;
        if !self.adapter.is_surface_supported(&surface) {
            return Err("replacement surface requires a different GPU".into());
        }
        let caps = surface.get_capabilities(&self.adapter);
        if !caps.formats.contains(&self.config.format) {
            return Err("replacement surface requires a different GPU configuration".into());
        }
        if !caps.present_modes.contains(&self.config.present_mode) {
            self.config.present_mode = wgpu::PresentMode::AutoVsync;
        }
        self.surface = Some(surface);
        Ok(())
    }

    fn acquire(&mut self, renderer: &Renderer, size: (u32, u32)) -> Result<Option<Drawable>> {
        let mut recovery = std::mem::take(&mut self.recovery);
        let result = recovery.acquire(
            |work| {
                if let Some(message) = self.lost.get() {
                    return Err((Failure::Fatal, format!("GPU device lost: {message}")));
                }
                if work == Rebuild::Surface {
                    self.replace()
                        .map_err(|e| (Failure::Fatal, e.to_string()))?;
                }
                let surface = self.surface.as_ref().expect("live GPU window");
                acquire_image(
                    renderer,
                    &mut self.config,
                    size,
                    work,
                    |config| surface.configure(&renderer.device, config),
                    || surface.get_current_texture(),
                )
            },
            |error| error.0,
        );
        self.recovery = recovery;
        Ok(result
            .map_err(|(_, message)| message)?
            .map(|(output, suboptimal)| Drawable {
                view: output.texture.create_view(&Default::default()),
                window: Some((output, suboptimal)),
            }))
    }
}

fn select_latest<T>(
    frames: &mut crate::FrameReceiver,
    acquire: impl FnOnce() -> Result<Option<T>>,
) -> Result<Option<(T, Option<&mut SoftwareVideo>, Geometry)>> {
    if !frames.has_frame() {
        return Ok(None);
    }
    // A vsync or resize wait can span multiple publications. Don't pin
    // a stale image before that wait or consume an upload on timeout.
    let Some(output) = acquire()? else {
        return Ok(None);
    };
    Ok(frames
        .select()
        .map(|(video, geometry)| (output, video, geometry)))
}

fn present_mode(wayland: bool, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    // Wayland already paces redraws with surface frame callbacks. A second
    // FIFO can cost an extra refresh. Mailbox keeps vsync but allows a
    // pending image to be replaced by a newer one.
    if wayland && supported.contains(&wgpu::PresentMode::Mailbox) {
        wgpu::PresentMode::Mailbox
    } else {
        wgpu::PresentMode::AutoVsync
    }
}

/// Some software Vulkan implementations advertise a non-CPU device type.
pub fn software_adapter(name: &str, kind: wgpu::DeviceType) -> bool {
    use retroflux_graphics::Acceleration;
    kind == wgpu::DeviceType::Cpu
        || Acceleration::from_renderer_name(name) == Acceleration::Software
}

/// Selection policy for a window's presentation device, not the core's renderer.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AdapterPolicy {
    /// Accept wgpu's compatible adapter, including software implementations.
    #[default]
    Compatible,
    /// Prefer hardware or unknown devices, allow software GL but not software Vulkan.
    PreferAccelerated,
}

fn window_priority(
    policy: AdapterPolicy,
    name: &str,
    kind: wgpu::DeviceType,
    backend: wgpu::Backend,
) -> Option<u8> {
    if policy == AdapterPolicy::Compatible || !software_adapter(name, kind) {
        return Some(0);
    }
    // Software GL can still display the library and native CPU-rendered frames.
    (backend != wgpu::Backend::Vulkan).then_some(1)
}

fn window_adapter(
    policy: AdapterPolicy,
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
) -> Result<wgpu::Adapter> {
    let preferred = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(surface),
        ..Default::default()
    }))?;
    let info = preferred.get_info();
    if window_priority(policy, &info.name, info.device_type, info.backend) == Some(0) {
        return Ok(preferred);
    }
    // Keep wgpu's default ordering unless it selected a software driver.
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
        .into_iter()
        .filter(|adapter| adapter.is_surface_supported(surface))
        .filter_map(|adapter| {
            let info = adapter.get_info();
            window_priority(policy, &info.name, info.device_type, info.backend)
                .map(|rank| (rank, adapter))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, adapter)| adapter)
        .ok_or_else(|| {
            format!(
                "Only software Vulkan is available ({}); use AdapterPolicy::Compatible to allow it",
                info.name
            )
            .into()
        })
}

impl Presenter {
    /// Accept wgpu's surface-compatible adapter, including software devices.
    pub fn new(window: impl Into<wgpu::SurfaceTarget<'static>>, scale: Scale) -> Result<Self> {
        Self::with_adapter_policy(window, scale, AdapterPolicy::default())
    }

    /// Create a window presenter with a host-selected device policy.
    pub fn with_adapter_policy(
        window: impl Into<wgpu::SurfaceTarget<'static>>,
        scale: Scale,
        policy: AdapterPolicy,
    ) -> Result<Self> {
        let instance = wgpu::Instance::default();
        let window = window.into();
        let handle = match &window {
            wgpu::SurfaceTarget::DisplayAndWindow(w) => w.window_handle().ok(),
            wgpu::SurfaceTarget::Window(w) => w.window_handle().ok(),
            _ => None,
        };
        let wayland =
            handle.is_some_and(|h| matches!(h.as_raw(), wgpu::rwh::RawWindowHandle::Wayland(_)));
        let (surface, source) = match window {
            wgpu::SurfaceTarget::DisplayAndWindow(window) => {
                let source = Arc::<dyn wgpu::DisplayAndWindowHandle>::from(window);
                (instance.create_surface(source.clone())?, Some(source))
            }
            other => (instance.create_surface(other)?, None),
        };
        let adapter = window_adapter(policy, &instance, &surface)?;
        // Defer configuration until the first non-empty physical window size.
        let mut config = surface
            .get_default_config(&adapter, 0, 0)
            .ok_or("no compatible GPU window format")?;
        config.present_mode =
            present_mode(wayland, &surface.get_capabilities(&adapter).present_modes);
        let renderer = Renderer::new(&adapter, config.format)?;
        let lost = Arc::new(std::sync::OnceLock::new());
        let signal = lost.clone();
        renderer.device.set_device_lost_callback(move |_, message| {
            let _ = signal.set(message);
        });
        Ok(Self {
            target: Target::Window(Box::new(Window {
                surface: Some(surface),
                config,
                instance,
                adapter,
                source,
                lost,
                recovery: Recovery::default(),
            })),
            renderer,
            scale,
        })
    }

    /// Compose into a fixed-size GPU image for a host-owned swapchain.
    /// The host must order its copy after each draw on the same queue.
    pub fn offscreen(
        adapter: &wgpu::Adapter,
        format: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> Result<(Self, wgpu::Texture)> {
        if width == 0
            || height == 0
            || !matches!(
                format,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            )
        {
            return Err("expected a nonempty RGBA8 or BGRA8 unorm target".into());
        }
        // A fixed handheld target needs neither desktop allocation pools
        // nor full WebGPU limits. Validate before opening any raw HAL device.
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        if !limits.check_limits(&adapter.limits()) {
            return Err("adapter below minimum compositor limits".into());
        }
        let renderer = Renderer::with_descriptor(
            adapter,
            format,
            &wgpu::DeviceDescriptor {
                required_limits: limits,
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            },
            crate::frame_shader::COVERAGE,
        )?;
        renderer.check_size((width, height))?;
        let allocation = renderer
            .device
            .push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = renderer
            .device
            .push_error_scope(wgpu::ErrorFilter::Internal);
        let texture = renderer.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("presentation target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        if let Some(error) =
            pollster::block_on(internal.pop()).or(pollster::block_on(allocation.pop()))
        {
            return Err(error.into());
        }
        Ok((
            Self {
                target: Target::Texture(texture.clone()),
                renderer,
                scale: Scale::Fit,
            },
            texture,
        ))
    }

    /// Device, submission queue and RGBA format for producing sampleable frames.
    /// This is **not** the window format. Create overlay pipelines with the
    /// target format passed to [Self::draw_composite] or [Self::draw_custom].
    pub fn gpu_context(&self) -> (wgpu::Device, wgpu::Queue, wgpu::TextureFormat) {
        let renderer = &self.renderer;
        (
            renderer.device.clone(),
            renderer.queue.clone(),
            renderer.source_format,
        )
    }

    /// Change the viewport on the next draw, including redraws of a paused frame.
    pub fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
    }

    /// Replace the effects applied before notifications and application graphics.
    /// Source passes precede viewport passes. An empty slice restores stock
    /// presentation. Compilation errors leave the current chain intact.
    pub fn set_shader_passes(&mut self, passes: &[ShaderPass<'_>]) -> Result<()> {
        self.renderer.set_shader_passes(passes)
    }

    /// Show the first 80 characters as a single line of uppercase ASCII on
    /// subsequent draws. Unsupported characters appear as `?`. Pass `None`
    /// or an empty string to clear it. The caller handles redraws and expiry.
    pub fn set_notification(&mut self, message: Option<&str>) {
        self.renderer.set_notification(message);
    }

    /// Release the previous session's image and overlays without recreating
    /// the surface, device or pipelines.
    pub fn clear_frame(&mut self) {
        self.renderer.reset_timeline();
        self.renderer.texture_cache.clear();
        self.renderer.shaders.clear_targets();
        self.set_notification(None);
    }

    /// Redraw the last image even if no new core frame arrived. Leave the
    /// latest upload pending until we have a drawable, not an unbounded queue
    /// of texture writes while the window is hidden.
    pub fn draw(
        &mut self,
        size: (u32, u32),
        video: &mut SoftwareVideo,
        geometry: Geometry,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some(output) = self.acquire(size)? else {
            return Ok(false);
        };
        self.present_video(output, size, Some(video), geometry, pre_present)
    }

    /// Select the newest publication only once a drawable is available.
    /// On success [crate::FrameReceiver::timing] identifies that selection.
    pub fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut crate::FrameReceiver,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some((output, video, geometry)) = select_latest(frames, || self.acquire(size))? else {
            return Ok(false);
        };
        self.present_video(output, size, video, geometry, pre_present)
    }

    fn present_video(
        &mut self,
        output: Drawable,
        size: (u32, u32),
        video: Option<&mut SoftwareVideo>,
        geometry: Geometry,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        if let Some(video) = video {
            self.renderer.update(video)?;
        } else {
            self.renderer.reset_timeline();
        }
        self.renderer
            .render(&output.view, size, geometry, self.scale)?;
        pre_present();
        self.present(output);
        Ok(self.renderer.frame.is_some())
    }

    /// Present application graphics instead of a video frame on the same
    /// surface. The callback submits its own commands before presentation.
    pub fn draw_custom(
        &mut self,
        size: (u32, u32),
        render: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            wgpu::TextureFormat,
            &wgpu::TextureView,
        ) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        self.draw_composite(size, None, render, pre_present)
    }

    /// Submit an optional video frame first so the caller can composite
    /// translucent controls over it using a load pass on the same drawable.
    pub fn draw_composite(
        &mut self,
        size: (u32, u32),
        background: Option<(&mut SoftwareVideo, Geometry)>,
        render: impl FnOnce(
            &wgpu::Device,
            &wgpu::Queue,
            wgpu::TextureFormat,
            &wgpu::TextureView,
        ) -> Result<()>,
        pre_present: impl FnOnce(),
    ) -> Result<bool> {
        let Some(output) = self.acquire(size)? else {
            return Ok(false);
        };
        if let Some((video, geometry)) = background {
            self.renderer.update(video)?;
            self.renderer
                .render(&output.view, size, geometry, self.scale)?;
        }
        render(
            &self.renderer.device,
            &self.renderer.queue,
            self.renderer.output_format,
            &output.view,
        )?;
        pre_present();
        self.present(output);
        Ok(true)
    }

    fn acquire(&mut self, size: (u32, u32)) -> Result<Option<Drawable>> {
        if size.0 == 0 || size.1 == 0 {
            return Ok(None);
        }
        match &mut self.target {
            Target::Window(window) => window.acquire(&self.renderer, size),
            Target::Texture(texture) => {
                if (texture.width(), texture.height()) != size {
                    return Err("incorrect presentation target size".into());
                }
                Ok(Some(Drawable {
                    view: texture.create_view(&Default::default()),
                    window: None,
                }))
            }
        }
    }

    fn present(&mut self, output: Drawable) {
        if let (Target::Window(window), Some((texture, suboptimal))) =
            (&mut self.target, output.window)
        {
            self.renderer.queue.present(texture);
            window.recovery.success(suboptimal);
        }
    }
}

struct Frame {
    image: Image,
    // Only the displayed hardware frame pins a producer slot. Cached views
    // keep wgpu handles alive but not the producer's Arc.
    lease: Option<Arc<wgpu::Texture>>,
    fresh: bool,
}

struct Renderer {
    rotation: crate::Rotation,
    max_dimension: u32,
    device: wgpu::Device,
    queue: wgpu::Queue,
    source_format: wgpu::TextureFormat,
    output_format: wgpu::TextureFormat,
    image_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    blit: wgpu::RenderPipeline,
    coverage: Option<shader::Coverage>,
    shaders: shader::Chain,
    #[cfg(feature = "slang")]
    slang: Option<Box<slang::Chain>>,
    frame: Option<Frame>,
    identity: Option<crate::software::FrameIdentity>,
    texture_cache: Vec<Image>,
    notification: Option<Image>,
    pending_notification: Option<String>,
}

impl Renderer {
    fn new(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> Result<Self> {
        Self::with_descriptor(
            adapter,
            format,
            &wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                // Mobile GPUs share system RAM. Avoid desktop-sized Vulkan allocation pools.
                #[cfg(target_os = "android")]
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            },
            crate::frame_shader::COVERAGE,
        )
    }

    fn with_descriptor(
        adapter: &wgpu::Adapter,
        format: wgpu::TextureFormat,
        descriptor: &wgpu::DeviceDescriptor<'_>,
        coverage_effect: &str,
    ) -> Result<Self> {
        #[cfg(feature = "slang")]
        let descriptor = &wgpu::DeviceDescriptor {
            required_features: descriptor.required_features
                | (adapter.features() & wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER),
            ..descriptor.clone()
        };
        let (device, queue) = crate::open_device(adapter, descriptor)?;
        let allocation = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let image_layout = Image::layout(&device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            bind_group_layouts: &[Some(&image_layout)],
            ..Default::default()
        });
        let blit = shader::pipeline(&device, &pipeline_layout, format, shader::NEAREST);
        let coverage = shader::Coverage::new(&device, &image_layout, format, coverage_effect);
        // Pipeline compilation has its own validation and linkage scopes. Check
        // resource creation and allocation first, even if compilation failed.
        let validation = pollster::block_on(validation.pop());
        let internal = pollster::block_on(internal.pop());
        let allocation = pollster::block_on(allocation.pop());
        if let Some(error) = allocation.or(internal).or(validation) {
            return Err(error.into());
        }
        let blit = blit?;
        let coverage = match coverage {
            Ok(coverage) => Some(coverage),
            // wgpu 31 reports shader generation and linkage failures as
            // Internal. Device loss is delivered separately via callback.
            Err(error @ (wgpu::Error::Validation { .. } | wgpu::Error::Internal { .. })) => {
                retroflux_core::log!("Area coverage rejected; using nearest scaling: {error}");
                None
            }
            Err(error) => return Err(error.into()),
        };
        // Match the surface transfer function so sRGB output doesn't apply
        // a second gamma correction to the core's already encoded colors.
        let source_format = if format.has_srgb_suffix() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        Ok(Self {
            rotation: Default::default(),
            max_dimension: device.limits().max_texture_dimension_2d,
            device,
            queue,
            source_format,
            output_format: format,
            image_layout,
            pipeline_layout,
            blit,
            coverage,
            shaders: shader::Chain::default(),
            #[cfg(feature = "slang")]
            slang: None,
            frame: None,
            identity: None,
            texture_cache: Vec::new(),
            notification: None,
            pending_notification: None,
        })
    }

    fn check_size(&self, (width, height): (u32, u32)) -> Result<()> {
        let limit = self.max_dimension;
        if width.max(height) > limit {
            return Err(format!("{width}x{height} exceeds GPU dimension limit {limit}").into());
        }
        Ok(())
    }

    fn set_notification(&mut self, message: Option<&str>) {
        // As with video, only enqueue a GPU write once we have a drawable.
        self.notification = None;
        self.pending_notification = message
            .filter(|text| !text.is_empty())
            .map(|text| text.chars().take(80).collect());
    }

    fn reset_timeline(&mut self) {
        self.frame = None;
        self.identity = None;
        #[cfg(feature = "slang")]
        if let Some(chain) = &mut self.slang {
            chain.clear();
        }
    }

    fn update(&mut self, video: &mut SoftwareVideo) -> Result<()> {
        self.rotation = video.rotation();
        let identity = video.identity;
        if self
            .identity
            .is_some_and(|old| old.timeline != identity.timeline)
        {
            self.reset_timeline();
        }
        // A geometry-only publication clones the pending upload or lease too.
        // Consume it without replacing the displayed image or advancing history.
        let cached = self.frame.is_some() && self.identity == Some(identity);
        if let Some(upload) = video.take_upload_if_needed(!cached)? {
            if !cached {
                self.upload(upload)?;
            }
        } else if let Some(texture) = video.take_texture()
            && !cached
        {
            self.set_texture(texture)?;
        }
        self.identity = Some(identity);
        Ok(())
    }

    fn set_texture(&mut self, texture: Arc<wgpu::Texture>) -> Result<()> {
        // Both channel orders sample as RGBA, but the transfer function
        // must still match the software upload and effect chain.
        let bgra = if self.source_format.has_srgb_suffix() {
            wgpu::TextureFormat::Bgra8UnormSrgb
        } else {
            wgpu::TextureFormat::Bgra8Unorm
        };
        if (texture.format() != self.source_format && texture.format() != bgra)
            || !texture
                .usage()
                .contains(wgpu::TextureUsages::TEXTURE_BINDING)
            || texture.dimension() != wgpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
            || texture.sample_count() != 1
        {
            return Err("expected a sampleable 2D GPU frame in the presenter format".into());
        }
        // Cover the bridge's full rotating pool, but bound retained views
        // when a mode change replaces the pool.
        let image = match self
            .texture_cache
            .iter()
            .find(|i| i.view.texture() == texture.as_ref())
        {
            Some(image) => image.clone(),
            None => {
                let image = Image::bind(&self.device, &self.image_layout, &texture);
                if self.texture_cache.len() == 5 {
                    self.texture_cache.remove(0);
                }
                self.texture_cache.push(image.clone());
                image
            }
        };
        self.frame = Some(Frame {
            image,
            lease: Some(texture),
            fresh: true,
        });
        Ok(())
    }

    fn upload(&mut self, (width, height, pixels): Upload<'_>) -> Result<()> {
        let size = (width, height);
        if self
            .frame
            .as_ref()
            .is_none_or(|frame| frame.lease.is_some() || frame.image.size() != size)
        {
            self.check_size(size)?;
            self.frame = Some(Frame {
                image: self.upload_image(size, "Core pixels"),
                lease: None,
                fresh: true,
            });
        }
        let frame = self.frame.as_mut().unwrap();
        frame.image.write(&self.queue, pixels);
        frame.fresh = true;
        Ok(())
    }

    fn upload_image(&self, size: (u32, u32), label: &str) -> Image {
        Image::new(
            &self.device,
            &self.image_layout,
            self.source_format,
            size,
            label,
            wgpu::TextureUsages::COPY_DST,
        )
    }

    fn render(
        &mut self,
        target: &wgpu::TextureView,
        size: (u32, u32),
        geometry: Geometry,
        scale: Scale,
    ) -> Result<()> {
        // Bind groups are built lazily, and submission can report validation
        // failures even when it returns an index. Scope the whole attempt.
        #[cfg(feature = "slang")]
        if self.slang.as_ref().is_some_and(|chain| chain.enabled()) && self.frame.is_some() {
            let device = self.device.clone();
            match slang::checked(&device, || self.render_once(target, size, geometry, scale)) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    self.slang.as_mut().unwrap().disable();
                    retroflux_core::log!("Disabling shader until the next game: {error}");
                    return slang::checked(&device, || {
                        self.render_once(target, size, geometry, scale)
                    });
                }
            }
        }
        self.render_once(target, size, geometry, scale)
    }

    fn render_once(
        &mut self,
        target: &wgpu::TextureView,
        size: (u32, u32),
        geometry: Geometry,
        scale: Scale,
    ) -> Result<()> {
        if let Some(message) = self.pending_notification.take() {
            let (width, height, pixels) = notification::rasterize(&message);
            let image = self.upload_image((width, height), "Notification");
            image.write(&self.queue, pixels.as_flattened());
            self.notification = Some(image);
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let output = if let Some(frame) = &self.frame {
                let rect = self
                    .rotation
                    .fit_with_limit(
                        size,
                        frame.image.size(),
                        geometry,
                        scale,
                        [self.max_dimension; 2],
                    )
                    .ok_or("invalid viewport")?;
                // The fit is in display axes. Undo the swap for shader inputs
                // and divisibility checks against the unrotated source texture.
                let viewport = self.rotation.size((rect.width, rect.height));
                #[cfg(feature = "slang")]
                let preset =
                    if let Some(chain) = self.slang.as_mut().filter(|chain| chain.enabled()) {
                        let aspect = geometry
                            .aspect_ratio
                            .unwrap_or_else(|| geometry.width as f32 / geometry.height as f32);
                        Some(chain.apply(
                            slang::Gpu {
                                device: &self.device,
                                queue: &self.queue,
                                layout: &self.image_layout,
                            },
                            &mut encoder,
                            frame,
                            viewport,
                            self.rotation,
                            aspect,
                        )?)
                    } else {
                        None
                    };
                #[cfg(not(feature = "slang"))]
                let preset = None;
                let coverage = self.coverage.as_ref().filter(|_| {
                    preset.is_none()
                        && self.shaders.is_empty()
                        && crate::frame_shader::fractional(frame.image.size(), viewport)
                });
                let (image, pipeline) = match preset {
                    Some(output) => output,
                    None => self.shaders.apply(&mut encoder, frame, viewport, |size| {
                        Image::new(
                            &self.device,
                            &self.image_layout,
                            self.source_format,
                            size,
                            "Shader target",
                            wgpu::TextureUsages::RENDER_ATTACHMENT,
                        )
                    }),
                };
                Some((image, pipeline.unwrap_or(&self.blit), rect, coverage))
            } else {
                None
            };
            let mut pass = render_pass(&mut encoder, target);
            if let Some((image, pipeline, rect, coverage)) = output {
                let pipeline = if let Some(coverage) = coverage {
                    pass.set_bind_group(1, &coverage.sampler, &[]);
                    &coverage.pipeline
                } else {
                    pipeline
                };
                image.draw(&mut pass, pipeline, rect, self.rotation);
            }
            if let Some(image) = &self.notification {
                image.draw(
                    &mut pass,
                    &self.blit,
                    notification::viewport(size, image.size()),
                    Default::default(),
                );
            }
        }
        self.queue
            .submit([encoder.finish()])
            .ok_or("GPU submission failed")?;
        if let Some(frame) = &mut self.frame {
            frame.fresh = false;
        }
        Ok(())
    }
}
