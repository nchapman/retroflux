//! The display queue is private to the event thread. The core still publishes
//! through the regular frame channel; no Vulkan handles cross into the worker.
#![allow(unsafe_code)]

use ash::khr;
use retroflux_core::Geometry;
use retroflux_frontend::playback::Game;
use retroflux_frontend::{AppResult, Application, Draw, Presentation, WgpuDisplay};
use retroflux_ui::{Frame, Ui};
use retroflux_video::{FrameReceiver, Presenter, Scale, SoftwareVideo};
use wgpu::hal::api::Vulkan;

use crate::{Device, renderer::Panel};

pub(crate) mod direct;
mod surface;
mod swapchain;

use surface::Surface;
use swapchain::Swapchain;

pub struct Screen {
    chain: Swapchain,
    display: WgpuDisplay,
    showing_video: bool,
}

fn instance_flags() -> wgpu::InstanceFlags {
    // PanVK on Mali-G31 reports zero conformance. Let hardware reach
    // the actual surface/presentation probe; choose still rejects software.
    wgpu::InstanceFlags::default() | wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER
}

fn instance() -> AppResult<wgpu::Instance> {
    let desc = wgpu::hal::InstanceDescriptor {
        name: "Retroflux",
        flags: instance_flags(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        telemetry: None,
        display: None,
    };
    // SAFETY: Use the system loader and preserve all HAL requirements. Add
    // only advertised KHR_display (not DRM acquisition, absent on fbdev).
    // Transfer sole ownership of this Vulkan instance to wgpu.
    unsafe {
        let raw = wgpu::hal::vulkan::Instance::init_with_callback(
            &desc,
            Some(Box::new(|args| {
                if args.extensions.contains(&khr::surface::NAME)
                    && !args.extensions.contains(&khr::display::NAME)
                    && args
                        .entry
                        .enumerate_instance_extension_properties(None)
                        .is_ok_and(|list| {
                            list.iter()
                                .any(|e| e.extension_name_as_c_str() == Ok(khr::display::NAME))
                        })
                {
                    args.extensions.push(khr::display::NAME);
                }
            })),
        )?;
        Ok(wgpu::Instance::from_hal::<Vulkan>(raw))
    }
}

fn choose<A, T>(
    adapters: impl IntoIterator<Item = (String, wgpu::DeviceType, A)>,
    mut try_present: impl FnMut(A) -> AppResult<T>,
) -> AppResult<T> {
    let mut reasons = Vec::new();
    for (name, kind, adapter) in adapters {
        let lower = name.to_ascii_lowercase();
        if kind == wgpu::DeviceType::Cpu
            || ["lavapipe", "llvmpipe", "swiftshader", "softpipe"]
                .iter()
                .any(|id| lower.contains(id))
        {
            reasons.push(format!("{name}: software device"));
            continue;
        }
        match try_present(adapter) {
            Ok(screen) => {
                eprintln!("Retroflux: Vulkan on {name} ({kind:?})");
                return Ok(screen);
            }
            Err(error) => reasons.push(format!("{name}: {error}")),
        }
    }
    if reasons.is_empty() {
        return Err("no compatible Vulkan adapters".into());
    }
    Err(reasons.join("; ").into())
}

/// Probe WSI before accepting a Vulkan request from a GLES library. The core
/// will negotiate its own instance, device and swapchain on this target.
pub fn probe_window(
    device: Device,
    fullscreen: bool,
) -> AppResult<(Option<sdl2::video::Window>, Option<u32>)> {
    let instance = instance()?;
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    choose(
        adapters.into_iter().map(|adapter| {
            let info = adapter.get_info();
            (
                format!("{} {}", info.name, info.driver),
                info.device_type,
                adapter,
            )
        }),
        |adapter| {
            let probe = |direct| {
                let mut surface = Surface::new(&adapter, device, fullscreen, direct)?;
                surface.probe_native()?;
                let rate = surface.refresh();
                Ok((surface.window.take(), rate))
            };
            match probe(false) {
                Err(_) if fullscreen => probe(true),
                result => result,
            }
        },
    )
}

pub fn open(device: Device, fullscreen: bool, app: &mut Application<Game>) -> AppResult<Screen> {
    let instance = instance()?;
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    choose(
        adapters.into_iter().map(|adapter| {
            let info = adapter.get_info();
            (
                format!("{} {}", info.name, info.driver),
                info.device_type,
                adapter,
            )
        }),
        |adapter| {
            let mut attempt = |direct| {
                let size = device.size();
                let surface = Surface::new(&adapter, device, fullscreen, direct)?;
                let format = surface.format()?;
                let (video, texture) = Presenter::offscreen(&adapter, format, size)?;
                let chain = Swapchain::new(surface, &video, texture)?;
                let mut screen = Screen {
                    chain,
                    display: WgpuDisplay::new(video),
                    showing_video: false,
                };
                // Compile the optional effect too, before a core is opened.
                screen.set_scanlines(true)?;
                screen.set_scanlines(false)?;
                // A rejected hardware request can return to software during load.
                // Never draw a game before the worker has selected its presenter.
                if !app.playing() {
                    let mut swapped = false;
                    let draw = app.draw(&mut screen, size, || swapped = true)?;
                    if draw.retry || !swapped {
                        return Err("no first library presentation".into());
                    }
                }
                eprintln!(
                    "Retroflux: {} {}x{}",
                    if direct {
                        "VK_KHR_display"
                    } else {
                        "SDL Vulkan"
                    },
                    size.0,
                    size.1
                );
                Ok(screen)
            };
            match attempt(false) {
                Ok(screen) => Ok(screen),
                Err(error) if fullscreen => attempt(true)
                    .map_err(|other| format!("SDL: {error}; VK_KHR_display: {other}").into()),
                Err(error) => Err(error),
            }
        },
    )
}

impl Panel for Screen {
    fn refresh_millihertz(&self) -> Option<u32> {
        self.chain.surface.refresh()
    }

    fn window_id(&self) -> Option<u32> {
        self.chain.surface.window.as_ref().map(|window| window.id())
    }
}

impl Screen {
    #[cfg(all(test, feature = "parity"))]
    pub fn lose_surface(&mut self) {
        self.chain.lose_surface();
    }

    #[cfg(all(test, feature = "parity"))]
    pub fn composed_frame(&self) -> (wgpu::Device, wgpu::Queue, wgpu::Texture) {
        let (device, queue, _) = self.display.video().gpu_context();
        (device, queue, self.chain.texture.clone())
    }

    /// Report any missed swap since the host last checked, even if another
    /// draw in the same update succeeded.
    pub fn take_retry(&mut self) -> bool {
        self.chain.take_retry()
    }

    pub fn showing_video(&self) -> bool {
        self.showing_video
    }

    fn composite<'a, M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: impl FnOnce() -> Option<(&'a mut SoftwareVideo, Geometry)>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let mut video = false;
        let shown = self.chain.present(
            || {
                let background = background();
                video = background.is_some();
                let mut composed = false;
                self.display
                    .draw_ui(size, ui, frame, background, || composed = true)?;
                Ok(composed)
            },
            before_present,
        )?;
        if shown {
            self.showing_video = video;
        }
        Ok(shown)
    }

    // Keep the native window alive while dropping its old swapchain and surface.
    pub fn into_window(mut self) -> Option<sdl2::video::Window> {
        self.chain.surface.window.take()
    }
}

impl Presentation for Screen {
    fn clear_frame(&mut self) {
        self.showing_video = false;
        self.display.clear_frame();
        self.set_scale(Scale::Fit);
        self.set_scanlines(false).expect("empty effect chain");
    }

    fn set_scale(&mut self, scale: Scale) {
        self.display.set_scale(scale);
    }

    fn set_scanlines(&mut self, enabled: bool) -> AppResult<()> {
        self.display.set_scanlines(enabled)
    }

    fn draw_latest(
        &mut self,
        size: (u32, u32),
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let mut video = false;
        let shown = self.chain.present(
            || {
                // An invalidation composes black but isn't a video publication.
                let mut composed = false;
                video = self.display.draw_latest(size, frames, || composed = true)?;
                Ok(composed)
            },
            before_present,
        )?;
        if shown {
            self.showing_video = video;
        }
        Ok(shown && video)
    }

    fn draw_overlay<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        frames: &mut FrameReceiver,
        before_present: impl FnOnce(),
    ) -> AppResult<Draw> {
        let shown = self.composite(size, ui, frame, || frames.latest(), before_present)?;
        Ok(Draw {
            retry: !shown && self.chain.retry_pending(),
            presented: if shown && self.showing_video {
                frames.timing()
            } else {
                None
            },
        })
    }

    fn draw_transition<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        frames: &mut FrameReceiver,
        direction: retroflux_ui::clean::Direction,
        before_present: impl FnOnce(),
    ) -> AppResult<Draw> {
        let mut draw = self.draw_overlay(size, ui, frame, frames, before_present)?;
        if direction != retroflux_ui::clean::Direction::Launch {
            draw.presented = None;
        }
        Ok(draw)
    }

    fn draw_ui<M>(
        &mut self,
        size: (u32, u32),
        ui: &mut Ui,
        frame: &Frame<M>,
        background: Option<(&mut SoftwareVideo, Geometry)>,
        before_present: impl FnOnce(),
    ) -> AppResult<bool> {
        let shown = self.composite(size, ui, frame, || background, before_present)?;
        Ok(!shown && self.chain.retry_pending())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::DeviceType::{Cpu, IntegratedGpu as Gpu, Other};

    #[test]
    fn enumerate_panvk_even_without_conformance() {
        assert!(
            instance_flags().contains(wgpu::InstanceFlags::ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER)
        );
    }

    #[test]
    fn never_try_software_even_if_misclassified() {
        let devices = [
            ("CPU".into(), Cpu, ()),
            ("Mesa llvmpipe".into(), Other, ()),
            ("SwiftShader".into(), Gpu, ()),
        ];
        let result = choose::<_, ()>(devices, |_| panic!());
        assert!(result.unwrap_err().to_string().contains("software"));
    }

    #[test]
    fn continue_after_unsupported_surface_or_failed_first_present() {
        let devices = [
            ("cpu".into(), Cpu, 0),
            ("headless".into(), Gpu, 1),
            ("bad".into(), Gpu, 2),
            ("panel".into(), Gpu, 3),
        ];
        let mut tried = Vec::new();
        let selected = choose(devices, |id| {
            tried.push(id);
            match id {
                1 => Err("unsupported surface".into()),
                2 => Err("present failed".into()),
                _ => Ok(id),
            }
        })
        .unwrap();
        assert_eq!(selected, 3);
        assert_eq!(tried, [1, 2, 3]);
    }
}
