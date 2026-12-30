//! Lockstep tests of a native SDK core and its trusted export. The caller owns
//! library loading, content, options and any process isolation.

use retroflux_core::{Button, Control, Host, InputSource, SaveRam, SaveState, Session, Step};
pub use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, Emulator, MemoryMap, NativeSession, VideoGeometry};

use crate::capture::{Capture, Output};
use crate::{Channel, Difference, check_memory_size, difference, native_memory};

/// A digital input snapshot. Use [`Frame`] for sticks too.
/// Panics on ports outside the four-player frame rather than dropping an input.
pub fn buttons(pressed: &[(u32, Button)]) -> Frame {
    assert!(
        pressed.iter().all(|&(port, _)| port < 4),
        "expected ports 0..4"
    );
    struct Pad<'a>(&'a [(u32, Button)]);
    impl InputSource for Pad<'_> {
        fn poll(&mut self) {}

        fn state(&self, port: u32, control: Control) -> i16 {
            i16::from(
                self.0
                    .iter()
                    .any(|&(p, b)| p == port && b.control() == control),
            )
        }
    }
    Frame::sample(&mut Pad(pressed))
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{side} {operation} at frame {frame}: {source}")]
    Machine {
        frame: u64,
        side: &'static str,
        operation: &'static str,
        #[source]
        source: CoreError,
    },
    #[error("frame {frame} {channel:?} (native vs export): {detail}", channel = .difference.channel, detail = .difference.detail)]
    Divergence { frame: u64, difference: Difference },
    #[error("frame {frame}: expected continuation, native {native:?}, export {export:?}")]
    Shutdown {
        frame: u64,
        native: Step,
        export: Step,
    },
    #[error(
        "frame {frame}: first state difference at byte {offset:#x} (native {native_len} bytes, export {export_len} bytes)"
    )]
    State {
        frame: u64,
        offset: usize,
        native_len: usize,
        export_len: usize,
    },
}

fn failed<T: Into<CoreError>>(
    frame: u64,
    side: &'static str,
    operation: &'static str,
) -> impl FnOnce(T) -> Error {
    move |source| Error::Machine {
        frame,
        side,
        operation,
        source: source.into(),
    }
}

fn equal(frame: u64, channel: Channel, native: &[u8], export: &[u8]) -> Result<(), Error> {
    if let Some(difference) = difference(channel, native, export) {
        return Err(Error::Divergence { frame, difference });
    }
    Ok(())
}

/// One pair of loaded sessions. Use the sessions directly for port-specific
/// assertions and option changes, not to advance either machine. Stop on error.
pub struct Parity<E, S> {
    pub native: NativeSession<E>,
    pub export: S,
    map: MemoryMap,
    left: Capture,
    right: Capture,
    frame: u64,
    ram_sizes: [Option<usize>; 2],
}

impl<E: Emulator, S: Session> Parity<E, S>
where
    S::Error: Into<CoreError>,
{
    /// Start the export on our host and compare power-on output, including AV.
    pub fn start(
        native: NativeSession<E>,
        start: impl FnOnce(&mut Host<'_>) -> Result<S, S::Error>,
    ) -> Result<Self, Error> {
        Self::start_with_geometry(native, VideoGeometry::EXACT, start)
    }

    /// Like [`Self::start`], with the same unscaled bounds and nominal base
    /// dimensions as the export macro. Only native AV metadata is projected;
    /// both images must still match in actual dimensions and visible pixels.
    pub fn start_with_geometry(
        native: NativeSession<E>,
        geometry: VideoGeometry,
        start: impl FnOnce(&mut Host<'_>) -> Result<S, S::Error>,
    ) -> Result<Self, Error> {
        let geometry = geometry
            .scaled(native.video_scale())
            .ok_or_else(|| failed(0, "native", "load")("video scale exceeds export limits"))?;
        let mut left = Capture::for_export(geometry);
        if !left.initial_mode(native.av_info()) {
            return Err(failed(0, "native", "load")(
                "initial AV mode exceeds exported geometry",
            ));
        }
        let map = native
            .memory_map()
            .map_err(failed(0, "native", "memory map"))?;
        let mut right = Capture::default();
        let export =
            start(&mut right.host(&mut Frame::default())).map_err(failed(0, "export", "load"))?;
        let mut pair = Self {
            native,
            export,
            map,
            left,
            right,
            frame: 0,
            ram_sizes: [None; 2],
        };
        pair.finish()?;
        Ok(pair)
    }

    /// Number of inputs supplied. Reset and restore do not rewind the test.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    fn begin(&mut self) {
        self.left.begin();
        self.right.begin();
    }

    fn finish(&mut self) -> Result<Output<'_>, Error> {
        let a = self
            .left
            .finish()
            .map_err(failed(self.frame, "native", "capture"))?;
        let b = self
            .right
            .finish()
            .map_err(failed(self.frame, "export", "capture"))?;
        equal(self.frame, Channel::Video, a.video, b.video)?;
        equal(self.frame, Channel::Audio, a.audio, b.audio)?;
        equal(
            self.frame,
            Channel::Av,
            a.av.expect("configured at load"),
            b.av.ok_or_else(|| failed(self.frame, "export", "capture")("missing AV mode"))?,
        )?;
        Ok(b)
    }

    /// Require both sessions to continue and all normalized output to match.
    /// Returns the export's observations for independent probe assertions.
    pub fn step(&mut self, input: Frame) -> Result<Output<'_>, Error> {
        self.frame += 1;
        self.begin();
        let mut a = input;
        let mut b = input;
        let native = self
            .native
            .step(&mut self.left.host(&mut a))
            .map_err(failed(self.frame, "native", "step"))?;
        let export = self
            .export
            .step(&mut self.right.host(&mut b))
            .map_err(failed(self.frame, "export", "step"))?;
        if native != Step::Continue || export != Step::Continue {
            return Err(Error::Shutdown {
                frame: self.frame,
                native,
                export,
            });
        }
        self.finish()
    }

    /// Pass the export's reset method (reset is not part of [`Session`]).
    pub fn reset(
        &mut self,
        reset: impl FnOnce(&mut S, &mut Host<'_>) -> Result<(), S::Error>,
    ) -> Result<(), Error> {
        self.begin();
        self.native
            .reset()
            .map_err(failed(self.frame, "native", "reset"))?;
        reset(
            &mut self.export,
            &mut self.right.host(&mut Frame::default()),
        )
        .map_err(failed(self.frame, "export", "reset"))?;
        self.finish()?;
        Ok(())
    }

    /// Reacquire a System, Vram, Save or Rtc snapshot on each call. Returns
    /// the matching bytes; no pointer into plugin memory is retained.
    pub fn memory(
        &mut self,
        channel: Channel,
        read: impl FnOnce(&mut S, &mut Host<'_>) -> Result<Vec<u8>, S::Error>,
    ) -> Result<Vec<u8>, Error> {
        let operation = match channel {
            Channel::System => "system RAM",
            Channel::Vram => "video RAM",
            Channel::Save => "battery",
            Channel::Rtc => "RTC",
            _ => "memory",
        };
        let memory = self
            .map
            .view(&self.native)
            .map_err(failed(self.frame, "native", operation))?;
        let native = native_memory(&self.native, &memory, channel, &mut self.ram_sizes)
            .map_err(failed(self.frame, "native", operation))?;
        let export = read(
            &mut self.export,
            &mut self.right.host(&mut Frame::default()),
        )
        .map_err(failed(self.frame, "export", operation))?;
        check_memory_size(export.len()).map_err(failed(self.frame, "export", operation))?;
        equal(self.frame, channel, &native, &export)?;
        Ok(export)
    }

    /// Compare live battery bytes, independently of the machine checkpoint.
    pub fn battery(&mut self) -> Result<Vec<u8>, Error>
    where
        S: SaveRam,
    {
        let size = self
            .export
            .save_ram_size(&mut self.right.host(&mut Frame::default()))
            .map_err(failed(self.frame, "export", "battery size"))?;
        check_memory_size(size).map_err(failed(self.frame, "export", "battery size"))?;
        self.memory(Channel::Save, |session, host| {
            let mut bytes = vec![0; size];
            session.read_save_ram(host, &mut bytes)?;
            Ok(bytes)
        })
    }

    /// Write host-owned battery data to both sessions and check the readback.
    pub fn restore_battery(&mut self, bytes: &[u8]) -> Result<(), Error>
    where
        S: SaveRam,
    {
        self.native
            .restore_save_ram(&mut self.left.host(&mut Frame::default()), bytes)
            .map_err(failed(self.frame, "native", "restore battery"))?;
        self.export
            .restore_save_ram(&mut self.right.host(&mut Frame::default()), bytes)
            .map_err(failed(self.frame, "export", "restore battery"))?;
        equal(self.frame, Channel::Save, bytes, &self.battery()?)
    }

    /// Require byte-identical machine images. Only one copy needs to be kept
    /// for cross-restore, since each side produced exactly these bytes.
    pub fn checkpoint(&mut self) -> Result<Vec<u8>, Error>
    where
        S: SaveState,
    {
        let a = self
            .native
            .capture_state(&mut self.left.host(&mut Frame::default()))
            .map_err(failed(self.frame, "native", "checkpoint"))?;
        let b = self
            .export
            .capture_state(&mut self.right.host(&mut Frame::default()))
            .map_err(failed(self.frame, "export", "checkpoint"))?;
        if a != b {
            return Err(Error::State {
                frame: self.frame,
                offset: a
                    .iter()
                    .zip(&b)
                    .position(|(x, y)| x != y)
                    .unwrap_or(a.len().min(b.len())),
                native_len: a.len(),
                export_len: b.len(),
            });
        }
        Ok(a)
    }

    /// Restore a matching checkpoint through both session APIs. Does not
    /// restore battery or RTC: check their live values separately.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), Error>
    where
        S: SaveState,
    {
        self.begin();
        self.native
            .restore_state(&mut self.left.host(&mut Frame::default()), bytes)
            .map_err(failed(self.frame, "native", "restore state"))?;
        self.export
            .restore_state(&mut self.right.host(&mut Frame::default()), bytes)
            .map_err(failed(self.frame, "export", "restore state"))?;
        self.finish()?;
        Ok(())
    }

    /// Unload the export on the same host, reporting teardown failures.
    pub fn close(
        mut self,
        close: impl FnOnce(S, &mut Host<'_>) -> Result<(), S::Error>,
    ) -> Result<(), Error> {
        close(self.export, &mut self.right.host(&mut Frame::default()))
            .map_err(failed(self.frame, "export", "close"))
    }
}
