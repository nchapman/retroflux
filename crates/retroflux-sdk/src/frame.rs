use std::{any::Any, cell::Cell, marker::PhantomData};

use retroflux_core::{AudioSink, AvInfo, AvSink, InputSource, PixelFormat, VideoFrame, VideoSink};

use crate::{Backend, Control, CoreError, Generation, Output, Renderer, Renderers, StereoSample};

pub(crate) enum Submission {
    Pixels(Option<PixelFormat>),
    Idle,
    Drawing,
    Ready,
    Repeated,
    Failed,
}

/// Packed rows in native byte order. Format determines the pixel word type.
pub enum Pixels<'a, const W: usize, const H: usize> {
    Rgb565(&'a [[u16; W]; H]),
    Xrgb1555(&'a [[u16; W]; H]),
    Xrgb8888(&'a [[u32; W]; H]),
}

/// A scoped borrow of the active implementation, without a presentation target.
/// Only available on the session thread during [`FrameContext::with_renderer`].
pub struct RendererAccess<'a, P> {
    renderer: &'a mut dyn Any,
    context: &'a dyn Any,
    invalidated: bool,
    picture: PhantomData<fn(&P)>,
}

impl<P: 'static> RendererAccess<'_, P> {
    /// First visit on this generation or after reset, restore, a live option
    /// change or accepted AV configuration. Rebuild from guest state here.
    pub fn invalidated(&self) -> bool {
        self.invalidated
    }

    /// Borrow the selected renderer and its live backend, or None if another
    /// registered implementation was selected. Dispatch once per batch, not per draw.
    pub fn get<B: Backend, R: Renderer<B, P>>(&mut self) -> Option<(&mut R, &B)> {
        Some((self.renderer.downcast_mut()?, self.context.downcast_ref()?))
    }
}

/// Optional delivery cache for one (port, motor) pair. Keep this outside
/// guest snapshots. A new motor is idle; invalidate it on reset and restore.
#[derive(Clone, Copy, Debug)]
pub struct MotorState(Option<u16>);

impl Default for MotorState {
    fn default() -> Self {
        Self(Some(0))
    }
}

impl MotorState {
    /// Forget the last submission, including a successful stop.
    pub fn invalidate(&mut self) {
        self.0 = None;
    }

    /// The last acknowledged request, not a measurement of physical output.
    pub fn acknowledged(&self) -> Option<u16> {
        self.0
    }

    /// Submit changes on retained frames. An unconfirmed request must not
    /// suppress the next one, even if the next strength returns to zero.
    pub fn submit(
        &mut self,
        frame: &mut FrameContext<'_>,
        port: u32,
        motor: crate::RumbleMotor,
        strength: u16,
    ) {
        if frame.execution().phase == crate::ExecutionPhase::Retained
            && (self.0 != Some(strength)
                || (strength != 0 && frame.av.rumble_needs_refresh(port, motor)))
        {
            self.0 = frame.set_rumble(port, motor, strength).then_some(strength);
        }
    }
}

/// Frame-scoped services. Input is already polled and stays stable for this call.
pub struct FrameContext<'a> {
    pub(crate) clock: &'a crate::SessionClock,
    pub(crate) execution: crate::Execution,
    pub(crate) mode: &'a mut AvInfo,
    pub(crate) work_generation: &'a mut Option<Generation>,
    pub(crate) can_repeat: &'a mut bool,
    pub(crate) av: &'a mut dyn AvSink,
    pub(crate) rtc: &'a [Cell<u8>],
    pub(crate) subsystem: &'a [crate::subsystem::Storage],
    pub(crate) battery: &'a [Cell<u8>],
    pub(crate) input: &'a dyn InputSource,
    pub(crate) audio: &'a mut dyn AudioSink,
    pub(crate) video: &'a mut dyn VideoSink,
    pub(crate) submission: Submission,
}

impl FrameContext<'_> {
    /// Host intent for this invocation only. Guest time and state must advance
    /// identically even when a presentation or audio batch will be discarded.
    pub fn execution(&self) -> crate::Execution {
        self.execution
    }

    /// Selected before input is polled, fixed for the loaded machine.
    pub fn output(&self) -> Output {
        match self.submission {
            Submission::Pixels(_) => Output::Pixels,
            _ => Output::Hardware,
        }
    }

    /// Run intermediate GPU work and return its result before continuing the
    /// guest. May be called repeatedly before drawing or repeating. No display
    /// target is acquired; successful submissions survive a discarded picture.
    /// Propagate errors: a failed visit terminates the step even if ignored.
    pub fn with_renderer<P: 'static, T>(
        &mut self,
        _display: &Renderers<P>,
        visit: impl FnOnce(RendererAccess<'_, P>) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        if !matches!(self.submission, Submission::Idle) {
            return self.reject("renderer work requires hardware before presentation");
        }
        self.submission = Submission::Drawing;
        let mut visit = Some(visit);
        let mut output = None;
        let graphics = self
            .video
            .graphics()
            .ok_or("graphics provider disappeared")?;
        graphics.work(&mut |generation, renderer, context| {
            let run = visit.take().ok_or("renderer visited twice")?;
            output = Some(run(RendererAccess {
                renderer,
                context,
                invalidated: *self.work_generation != Some(generation),
                picture: PhantomData,
            })?);
            *self.work_generation = Some(generation);
            Ok(())
        })?;
        let value = output.ok_or("graphics provider skipped renderer work")?;
        self.submission = Submission::Idle;
        Ok(value)
    }

    /// Draw with the selected renderer, borrowing the picture only until return.
    /// The session publishes only after the guest and AV validation succeed.
    pub fn render<P: 'static>(
        &mut self,
        _display: &Renderers<P>,
        picture: &P,
    ) -> Result<(), CoreError> {
        if !matches!(self.submission, Submission::Idle) {
            return self.reject("hardware output unavailable or already submitted");
        }
        self.submission = Submission::Drawing;
        let size = self.mode.geometry;
        self.video
            .graphics()
            .ok_or("graphics provider disappeared")?
            .render(picture, (size.width, size.height), !*self.can_repeat)?;
        self.submission = Submission::Ready;
        Ok(())
    }

    fn reject<T>(&mut self, message: &'static str) -> Result<T, CoreError> {
        self.submission = match self.submission {
            Submission::Drawing | Submission::Ready => Submission::Drawing,
            _ => Submission::Failed,
        };
        Err(message.into())
    }

    fn check_pixels(&mut self, format: PixelFormat) -> Result<(), CoreError> {
        match self.submission {
            Submission::Pixels(expected) if expected.is_none_or(|f| f == format) => Ok(()),
            _ => self.reject("pixel submission does not match selected video output"),
        }
    }

    pub(crate) fn commit(&mut self) -> Result<(), CoreError> {
        match self.submission {
            // Drop discards the unpublished target, not intermediate guest work.
            Submission::Ready if !self.execution.video => Ok(()),
            Submission::Ready => {
                self.video
                    .graphics()
                    .ok_or("graphics provider disappeared")?
                    .finish()?;
                self.submission = Submission::Idle;
                *self.can_repeat = true;
                Ok(())
            }
            Submission::Repeated if !self.video.repeat_frame() => {
                Err("host rejected an advertised hardware repeat".into())
            }
            Submission::Drawing | Submission::Failed => {
                Err("invalid or failed graphics submission".into())
            }
            _ => Ok(()),
        }
    }

    /// External wall time. Sample explicitly, not as an emulation timer.
    pub fn clock(&self) -> &crate::SessionClock {
        self.clock
    }

    /// Battery-backed bytes shared with the frontend between frames.
    pub fn save_ram(&self) -> &[Cell<u8>] {
        self.battery
    }

    /// Real-time clock bytes shared with the frontend between frames.
    pub fn rtc(&self) -> &[Cell<u8>] {
        self.rtc
    }

    /// Persistent storage for a present subsystem component, if enabled.
    pub fn subsystem_memory(&self, id: u32) -> Option<&[Cell<u8>]> {
        self.subsystem
            .iter()
            .find(|region| region.id == id)
            .map(|region| region.bytes.as_ref())
    }

    /// Read all save RAM into `dst`. A length mismatch leaves `dst` unchanged.
    pub fn copy_save_ram_into(&self, dst: &mut [u8]) -> Result<(), &'static str> {
        read_cells(self.save_ram(), dst)
    }

    /// Replace all save RAM. A length mismatch leaves save RAM unchanged.
    pub fn copy_save_ram_from(&self, src: &[u8]) -> Result<(), &'static str> {
        write_cells(self.save_ram(), src)
    }

    /// Read all RTC bytes into `dst`. A length mismatch leaves `dst` unchanged.
    pub fn copy_rtc_into(&self, dst: &mut [u8]) -> Result<(), &'static str> {
        read_cells(self.rtc(), dst)
    }

    /// Replace all RTC bytes. A length mismatch leaves the RTC unchanged.
    pub fn copy_rtc_from(&self, src: &[u8]) -> Result<(), &'static str> {
        write_cells(self.rtc(), src)
    }

    /// Apply a complete mode now. Update the machine's AV info only on success.
    #[must_use]
    pub fn configure(&mut self, info: AvInfo) -> bool {
        if !matches!(self.submission, Submission::Idle | Submission::Pixels(_))
            || !info.is_valid()
            || !self.av.configure(info)
        {
            return false;
        }
        *self.mode = info;
        *self.work_generation = None;
        *self.can_repeat = false;
        true
    }

    /// Request counter-clockwise quarter turns for presentation only. Keep
    /// submitting pixels in core order; a host may decline the transform.
    pub fn set_rotation(&mut self, turns: u32) -> bool {
        self.execution.phase != crate::ExecutionPhase::Speculative
            && self.video.set_rotation(turns % 4)
    }

    /// Request a temporary frontend notification, if supported.
    pub fn message(&mut self, text: &str, frames: u32) -> bool {
        self.execution.phase == crate::ExecutionPhase::Retained && self.av.message(text, frames)
    }

    /// Request a controller motor strength. Zero stops the motor. An unsupported
    /// host or port returns false; emulation must not depend on the result.
    pub fn set_rumble(&mut self, port: u32, motor: crate::RumbleMotor, strength: u16) -> bool {
        self.execution.phase == crate::ExecutionPhase::Retained
            && self.av.set_rumble(port, motor, strength)
    }

    /// Present the previous frame again if available; otherwise draw normally.
    /// A new load, reset, restore, live option or accepted AV configuration
    /// requires a fresh presentation before another repeat. Pixel sinks can
    /// receive multiple presentations per step; hardware gets one draw or repeat.
    #[must_use]
    pub fn repeat_frame(&mut self) -> bool {
        if !matches!(self.submission, Submission::Idle | Submission::Pixels(_))
            || !*self.can_repeat
            || !self.video.supports_repeat()
            || (matches!(self.submission, Submission::Pixels(_)) && !self.video.repeat_frame())
        {
            return false;
        }
        if matches!(self.submission, Submission::Idle) {
            self.submission = Submission::Repeated;
        }
        true
    }

    /// Read all digital controls from the already-polled port, e.g.
    /// `frame.joypad(0).pressed(Button::Start)`.
    pub fn joypad(&self, port: u32) -> crate::Joypad {
        self.input.joypad(port)
    }

    pub fn input(&self, port: u32, control: Control) -> i16 {
        self.input.state(port, control)
    }

    /// Submit borrowed `[left, right]` frames without repacking them.
    /// As with [`Self::write_audio`], a short write is an error.
    pub fn write_audio_pairs(&mut self, pairs: &[[i16; 2]]) -> Result<(), CoreError> {
        self.write_audio(StereoSample::from_pairs(pairs))
    }

    /// A short write is an error rather than silently dropping stereo frames.
    pub fn write_audio(&mut self, samples: &[StereoSample]) -> Result<(), CoreError> {
        if !self.execution.audio {
            return Ok(());
        }
        let written = self.audio.write_samples(samples);
        if written != samples.len() {
            return Err(
                format!("audio sink accepted {written} of {} frames", samples.len()).into(),
            );
        }
        Ok(())
    }

    /// Present RGB565 rows. Stride counts pixels; final row padding is optional.
    pub fn present_rgb565(
        &mut self,
        pixels: &[u16],
        width: u32,
        height: u32,
        stride: usize,
    ) -> Result<(), CoreError> {
        self.present_slice(pixels, width, height, stride, PixelFormat::Rgb565)
    }

    /// Present XRGB1555 rows. Stride counts pixels; final row padding is optional.
    pub fn present_xrgb1555(
        &mut self,
        pixels: &[u16],
        width: u32,
        height: u32,
        stride: usize,
    ) -> Result<(), CoreError> {
        self.present_slice(pixels, width, height, stride, PixelFormat::Xrgb1555)
    }

    /// Present XRGB8888 rows. Stride counts pixels; final row padding is optional.
    pub fn present_xrgb8888(
        &mut self,
        pixels: &[u32],
        width: u32,
        height: u32,
        stride: usize,
    ) -> Result<(), CoreError> {
        self.present_slice(pixels, width, height, stride, PixelFormat::Xrgb8888)
    }

    fn present_slice<T: bytemuck::Pod>(
        &mut self,
        pixels: &[T],
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<(), CoreError> {
        // A wrong output or format is a protocol violation even if the
        // slice is malformed. Correct-mode buffer errors remain recoverable.
        self.check_pixels(format)?;
        if width == 0 || height == 0 || stride < width as usize {
            return Err("invalid frame dimensions or stride".into());
        }
        let pitch = stride
            .checked_mul(size_of::<T>())
            .ok_or("frame pitch overflow")?;
        let required = stride
            .checked_mul(height as usize - 1)
            .and_then(|offset| offset.checked_add(width as usize))
            .ok_or("frame size overflow")?;
        let visible = pixels.get(..required).ok_or("frame buffer is too short")?;
        let geometry = self.mode.geometry;
        if width != geometry.width || height != geometry.height {
            return self.reject("pixel dimensions do not match the accepted AV mode");
        }
        if !self.execution.video {
            return Ok(());
        }
        *self.can_repeat = true;
        self.video.submit_frame(VideoFrame {
            data: bytemuck::cast_slice(visible),
            width,
            height,
            pitch,
            format,
        });
        Ok(())
    }

    /// Submit packed rows in the exact raster accepted by [`Self::configure`]
    /// or the initial mode. Multiple software presentations per step are allowed.
    ///
    /// All pixel methods validate even when video is suppressed. A wrong output,
    /// declared format or raster fails the step even if the error is ignored.
    /// Invalid slice layouts (empty, short, bad stride or overflow) can be retried.
    pub fn present<const W: usize, const H: usize>(
        &mut self,
        pixels: Pixels<'_, W, H>,
    ) -> Result<(), CoreError> {
        const { assert!(W > 0 && H > 0 && W <= u32::MAX as usize && H <= u32::MAX as usize) };
        let (width, height) = (W as u32, H as u32);
        match pixels {
            Pixels::Rgb565(rows) => self.present_rgb565(rows.as_flattened(), width, height, W),
            Pixels::Xrgb1555(rows) => self.present_xrgb1555(rows.as_flattened(), width, height, W),
            Pixels::Xrgb8888(rows) => self.present_xrgb8888(rows.as_flattened(), width, height, W),
        }
    }
}

impl Drop for FrameContext<'_> {
    fn drop(&mut self) {
        if matches!(self.submission, Submission::Ready | Submission::Drawing)
            && let Some(graphics) = self.video.graphics()
        {
            graphics.discard();
        }
    }
}

/// Read a whole persistent region or subslice. On length mismatch, write nothing.
pub fn read_cells(cells: &[Cell<u8>], dst: &mut [u8]) -> Result<(), &'static str> {
    if cells.len() != dst.len() {
        return Err("destination length does not match persistent storage");
    }
    for (byte, cell) in dst.iter_mut().zip(cells) {
        *byte = cell.get();
    }
    Ok(())
}

/// Publish a whole persistent region or subslice. On length mismatch, write nothing.
pub fn write_cells(cells: &[Cell<u8>], src: &[u8]) -> Result<(), &'static str> {
    if cells.len() != src.len() {
        return Err("source length does not match persistent storage");
    }
    for (cell, &byte) in cells.iter().zip(src) {
        cell.set(byte);
    }
    Ok(())
}
