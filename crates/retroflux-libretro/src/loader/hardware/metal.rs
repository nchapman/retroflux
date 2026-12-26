//! One IOSurface shared by a CGL rectangle texture and a Metal copy source.
//! The returned frames own separate storage, so only the copy must finish
//! before GL can write the surface again.

use std::ffi::c_void;

use glow::HasContext;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString};
use objc2_io_surface::{
    IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat,
    kIOSurfaceWidth,
};
use objc2_metal::{MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor};
use retroflux_gpu::{Frame, MetalSource, Output};

use super::Target;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLGetCurrentContext() -> *mut c_void;
    fn CGLTexImageIOSurface2D(
        context: *mut c_void,
        target: u32,
        internal_format: u32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        surface: &IOSurfaceRef,
        plane: u32,
    ) -> i32;
}

pub(super) struct Transfer {
    output: Output,
    mailbox: Option<Mailbox>,
}

struct Mailbox {
    size: (u32, u32),
    destination: Destination,
    source: MetalSource,
}

struct Destination {
    framebuffer: glow::NativeFramebuffer,
    texture: glow::NativeTexture,
}

impl Transfer {
    pub(super) fn new(output: Output) -> Self {
        Self {
            output,
            mailbox: None,
        }
    }

    // On final teardown the unshared CGL context reclaims its own names.
    // Retire them explicitly on resize or failure while it is still current.
    pub(super) fn clear(&mut self, target: &Target) {
        if let Some(mailbox) = self.mailbox.take() {
            drop(mailbox.source);
            mailbox.destination.destroy(target);
        }
    }

    pub(super) fn render(
        &mut self,
        target: &Target,
        width: u32,
        height: u32,
        flip_y: bool,
    ) -> Result<Frame, String> {
        target.clear_errors()?;
        let size = (width, height);
        let result = if let Some(mailbox) = &mut self.mailbox
            && mailbox.size == size
        {
            mailbox
                .source
                .prepare()
                .map_err(String::from)
                .and_then(|()| mailbox.destination.blit(target, size, flip_y))
                .and_then(|()| mailbox.source.receive())
        } else {
            self.clear(target);
            let mailbox = autoreleasepool(|_| Mailbox::new(&self.output, target, size, flip_y))?;
            self.mailbox.insert(mailbox).source.receive()
        };
        if result.is_err() {
            self.clear(target);
        }
        result
    }
}

fn properties(width: u32, height: u32) -> CFRetained<CFDictionary<CFString, CFNumber>> {
    // Leave row and allocation alignment to IOSurface, even for odd widths.
    // SAFETY: These are immutable framework CFString constants.
    let keys = unsafe {
        [
            kIOSurfaceWidth,
            kIOSurfaceHeight,
            kIOSurfaceBytesPerElement,
            kIOSurfacePixelFormat,
        ]
    };
    CFDictionary::from_slices(
        &keys,
        &[
            &CFNumber::new_i64(width.into()),
            &CFNumber::new_i64(height.into()),
            &CFNumber::new_i32(4),
            &CFNumber::new_i32(i32::from_be_bytes(*b"BGRA")),
        ],
    )
}

impl Mailbox {
    fn new(
        output: &Output,
        target: &Target,
        size: (u32, u32),
        flip_y: bool,
    ) -> Result<Self, String> {
        let (width, height) = size;
        let device = output.metal_device().ok_or("display is not using Metal")?;
        // SAFETY: Output owns the borrowed MTLDevice throughout this call.
        let device = unsafe { &*device.cast::<ProtocolObject<dyn MTLDevice>>() };
        // SAFETY: All four IOSurface keys take CFNumber values. The caller
        // checked the nonzero extent against the GL target before rendering.
        let surface = unsafe { IOSurfaceRef::new(properties(width, height).as_opaque()) }
            .ok_or("IOSurfaceCreate failed")?;
        // SAFETY: One non-mipmapped 2D image matching the sole BGRA plane.
        let descriptor = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        descriptor.setStorageMode(if cfg!(target_arch = "aarch64") {
            MTLStorageMode::Shared
        } else {
            MTLStorageMode::Managed
        });
        let texture = device
            .newTextureWithDescriptor_iosurface_plane(&descriptor, &surface, 0)
            .ok_or("Metal could not import the BGRA IOSurface")?;
        let destination = Destination::new(target, size, &surface)?;
        let source = destination.blit(target, size, flip_y).and_then(|()| {
            // SAFETY: The full plane was written and GL finished. Output
            // retains this device's texture (and thus its IOSurface storage).
            unsafe {
                output.metal_source(
                    Retained::as_ptr(&texture).cast_mut().cast(),
                    width,
                    height,
                    true,
                )
            }
        });
        match source {
            Ok(source) => Ok(Self {
                size,
                destination,
                source,
            }),
            Err(error) => {
                destination.destroy(target);
                Err(error)
            }
        }
    }
}

impl Destination {
    fn new(target: &Target, size: (u32, u32), surface: &IOSurfaceRef) -> Result<Self, String> {
        let gl = &target.gl;
        // SAFETY: The owning CGL 4.1 context is current. CGLIOSurface.h
        // specifies rectangle storage and BGRA/8_8_8_8_REV for RGBA8.
        unsafe {
            let texture = gl.create_texture().inspect_err(|_| {
                let _ = target.error_code();
            })?;
            let framebuffer = gl.create_framebuffer().inspect_err(|_| {
                if target.error_code().is_ok() {
                    gl.delete_texture(texture);
                }
            })?;
            let destination = Self {
                framebuffer,
                texture,
            };
            let previous = gl.get_parameter_texture(glow::TEXTURE_BINDING_RECTANGLE);
            let draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            gl.bind_texture(glow::TEXTURE_RECTANGLE, Some(texture));
            let status = CGLTexImageIOSurface2D(
                CGLGetCurrentContext(),
                glow::TEXTURE_RECTANGLE,
                glow::RGBA8,
                size.0 as i32,
                size.1 as i32,
                glow::BGRA,
                glow::UNSIGNED_INT_8_8_8_8_REV,
                surface,
                0,
            );
            gl.bind_texture(glow::TEXTURE_RECTANGLE, previous);
            if status != 0 {
                target.error_code()?;
                destination.destroy(target);
                return Err(format!("CGLTexImageIOSurface2D failed ({status})"));
            }
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_RECTANGLE,
                Some(texture),
                0,
            );
            let status = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            let error = target.error_code()?;
            if status != glow::FRAMEBUFFER_COMPLETE || error != glow::NO_ERROR {
                destination.destroy(target);
                return Err(format!(
                    "IOSurface framebuffer failed ({status:#x}, GL {error:#x})"
                ));
            }
            Ok(destination)
        }
    }

    fn blit(&self, target: &Target, size: (u32, u32), flip_y: bool) -> Result<(), String> {
        let gl = &target.gl;
        let (w, h) = (size.0 as i32, size.1 as i32);
        let (y0, y1) = if flip_y { (h, 0) } else { (0, h) };
        // SAFETY: Both FBOs belong to the current GL context. The source
        // contains this extent and the destination is exactly this size.
        unsafe {
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let draw = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let srgb = gl.is_enabled(glow::FRAMEBUFFER_SRGB);
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            // GL 4.1 blits use only viewport zero; preserve all other enables.
            if scissor {
                gl.disable_draw_buffer(glow::SCISSOR_TEST, 0);
            }
            if srgb {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target.framebuffer));
            let buffer = gl.get_parameter_i32(glow::READ_BUFFER) as u32;
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.framebuffer));
            gl.blit_framebuffer(
                0,
                0,
                w,
                h,
                0,
                y0,
                w,
                y1,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.read_buffer(buffer);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw);
            if srgb {
                gl.enable(glow::FRAMEBUFFER_SRGB);
            }
            if scissor {
                gl.enable_draw_buffer(glow::SCISSOR_TEST, 0);
            }
            gl.finish();
        }
        let error = target.error_code()?;
        if error != glow::NO_ERROR {
            return Err(format!("GL IOSurface blit failed ({error:#x})"));
        }
        Ok(())
    }

    fn destroy(self, target: &Target) {
        if !target.lost.get() {
            // SAFETY: Only the owning current context deletes these names.
            unsafe {
                target.gl.delete_framebuffer(self.framebuffer);
                target.gl.delete_texture(self.texture);
            }
        }
    }
}

#[test]
fn odd_width_bgra_surface_keeps_the_exact_frame_extent() {
    let props = properties(637, 479);
    // SAFETY: These are immutable framework CFString constants.
    unsafe {
        assert_eq!(props.get(kIOSurfaceWidth).unwrap().as_i32(), Some(637));
        assert_eq!(props.get(kIOSurfaceHeight).unwrap().as_i32(), Some(479));
        assert_eq!(
            props.get(kIOSurfaceBytesPerElement).unwrap().as_i32(),
            Some(4)
        );
        assert_eq!(
            props.get(kIOSurfacePixelFormat).unwrap().as_i32(),
            Some(0x42475241)
        );
    }
}
