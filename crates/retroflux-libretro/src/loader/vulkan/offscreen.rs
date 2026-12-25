use std::any::Any;

use ash::vk;
use retroflux_core::graphics::{
    Api, Driver, Generation, GraphicsError, RendererWork, Video, VkRequirements,
};
use retroflux_graphics::vulkan::VkContext;

use super::frame::Source;
use super::{Negotiation, Vulkan};
use crate::loader::offscreen::Device;

struct Offscreen {
    driver: Option<Driver<VkContext>>,
    backend: Vulkan,
}

pub(in crate::loader) fn create(
    video: Video,
    requirements: VkRequirements,
    extent: (u32, u32),
) -> Result<(Box<dyn Device>, Generation), GraphicsError> {
    let mut backend = Vulkan::new()?;
    backend.prepare(Negotiation::default())?;
    let vk = sdk_context(&backend, requirements)?;
    let driver = Driver::create(video, vk, Api::Vulkan(requirements))?;
    let generation = driver.generation();
    let mut device = Box::new(Offscreen {
        driver: Some(driver),
        backend,
    });
    // Check that the first render target can be allocated before committing
    // the session to Vulkan, while a declared fallback is still possible.
    device.begin(extent)?;
    device.discard();
    Ok((device, generation))
}

fn sdk_context(backend: &Vulkan, requirements: VkRequirements) -> Result<VkContext, GraphicsError> {
    let session = backend.active.as_ref().unwrap();
    let context = &session.context;
    let shared = session.shared.clone();
    let queue = context.queue;
    // SAFETY: These objects belong to the same live device and graphics queue.
    // Offscreen retains the owner through renderer and slot teardown.
    unsafe {
        VkContext::new(
            context.instance().clone(),
            context.gpu,
            context.device.clone(),
            context.family,
            requirements,
            move |device, submits, fence| {
                shared.with_queue(|| device.queue_submit(queue, submits, fence))
            },
        )
    }
}

#[test]
#[ignore = "requires a Vulkan device"]
fn discarded_resize_keeps_the_last_published_vulkan_target() {
    use retroflux_core::graphics::Backend;

    let mut backend = Vulkan::new().unwrap();
    backend.prepare(Negotiation::default()).unwrap();
    let mut context = sdk_context(&backend, VkRequirements::GRAPHICS).unwrap();
    // SAFETY: No commands are submitted, so all slots are always retired.
    unsafe {
        context.begin(0, (8, 8)).unwrap();
        let first = context.frame((8, 8), true).target_id();
        context.end().unwrap();
        context.begin(0, (16, 8)).unwrap();
        assert_ne!(context.frame((16, 8), true).target_id(), first);
        context.discard();
        context.begin(0, (8, 8)).unwrap();
        let reused = context.frame((8, 8), false).target_id();
        context.end().unwrap();
        context.release();
        assert_eq!(reused, first);
    }
}

impl Offscreen {
    fn begin(&mut self, extent: (u32, u32)) -> Result<(), GraphicsError> {
        let context = self.driver.as_mut().unwrap().context_mut();
        let shared = &self.backend.active.as_ref().unwrap().shared;
        // SAFETY: GPU transfer waits for the next slot before advancing the
        // index; readback retires synchronously. Discard never submits.
        unsafe { context.begin(shared.index(), extent) }
    }
}

impl Device for Offscreen {
    fn prepare(&mut self, _extent: (u32, u32)) -> Result<Generation, GraphicsError> {
        Ok(self.driver.as_ref().unwrap().generation())
    }

    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), GraphicsError> {
        self.driver.as_mut().unwrap().work(work)
    }

    fn render(
        &mut self,
        picture: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), GraphicsError> {
        self.begin(extent)?;
        let driver = self.driver.as_mut().unwrap();
        driver.render(picture, extent, invalidated)?;
        let output = driver.context_mut().end()?;
        let session = self.backend.active.as_ref().unwrap();
        let mut frame = session.shared.setup();
        frame.source = Some(Source {
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            view: output.view,
            #[cfg(all(target_os = "linux", feature = "gpu"))]
            view_type: vk::ImageViewType::TYPE_2D,
            image: output.image,
            layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            format: output.format,
            components: vk::ComponentMapping::default(),
            range: vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1),
            family: session.context.family,
        });
        frame.commands.clear();
        frame.commands.push(output.command);
        Ok(())
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn connect(&mut self, output: retroflux_gpu::Output) -> Result<(), String> {
        self.backend.connect(output)
    }

    #[cfg(all(target_os = "linux", feature = "gpu"))]
    fn transfer(
        &mut self,
        (width, height): (u32, u32),
    ) -> Result<Option<retroflux_gpu::Frame>, GraphicsError> {
        Ok(self.backend.render(width, height, false)?)
    }

    fn read(
        &mut self,
        (width, height): (u32, u32),
        pixels: &mut Vec<u8>,
    ) -> Result<(), GraphicsError> {
        // Vulkan::read checks that a failed GPU attempt didn't consume this frame.
        self.backend.read(width, height, pixels)?;
        Ok(())
    }

    fn discard(&mut self) {
        self.driver.as_mut().unwrap().context_mut().discard();
        *self.backend.active.as_ref().unwrap().shared.setup() = Default::default();
    }
}

fn destroy_when_idle(idle: impl FnMut() -> Result<(), vk::Result>, destroy: impl FnOnce()) {
    if super::context::retire(idle).is_ok() {
        destroy();
    }
}

#[test]
fn offscreen_cleanup_retries_allocation_failure_but_abandons_a_lost_device() {
    for (retry, expected) in [(Ok(()), true), (Err(vk::Result::ERROR_DEVICE_LOST), false)] {
        let mut waits = [Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY), retry].into_iter();
        let mut destroyed = false;
        destroy_when_idle(|| waits.next().unwrap(), || destroyed = true);
        assert_eq!(destroyed, expected);
        assert!(waits.next().is_none());
    }
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        let mut driver = self.driver.take().unwrap();
        let context = &self.backend.active.as_ref().unwrap().context;
        // SAFETY: Retire all in-flight transfers before releasing their source
        // images and command pools. Abandon handles on device loss.
        destroy_when_idle(
            || unsafe { context.device.device_wait_idle() },
            || {
                // SAFETY: Device idle, no other leases, owner still alive.
                unsafe { driver.context_mut().release() };
                driver.destroy();
            },
        );
    }
}
