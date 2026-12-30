//! First-divergence comparison of trusted native emulators and [export parity](parity) tests.
//! See `docs/native-comparison.md` for the replay and observation contracts.

pub mod capture;
mod difference;
pub mod parity;

use std::borrow::Cow;

use retroflux_recording::{Frame, Replay, content_id};
use retroflux_sdk::{
    Content, CoreError, Emulator, Load, MemoryMap, MemoryView, NativeSession, RamView,
};

use capture::{Capture, Output};
pub use difference::{ByteDifference, Difference, RumbleDifference, difference};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Video,
    Audio,
    Av,
    Rumble,
    System,
    Vram,
    Save,
    Rtc,
}

/// Final compared boundary. Both machines may have shut down before replay end.
#[derive(Debug, PartialEq, Eq)]
pub struct Comparison {
    /// Zero at load; otherwise the one-based replay step.
    pub frame: u64,
    /// Neutral at load; otherwise the complete input supplied to both machines.
    pub input: Frame,
    pub reference_shutdown: bool,
    pub candidate_shutdown: bool,
    /// All differing selected channels, in request order, at this boundary.
    pub differences: Vec<Difference>,
}

impl Comparison {
    /// Shutdown is compared independently of the selected channels.
    pub fn matched(&self) -> bool {
        self.reference_shutdown == self.candidate_shutdown && self.differences.is_empty()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("select at least one comparison channel")]
    EmptySelection,
    #[error("duplicate comparison channel {0:?}")]
    Duplicate(Channel),
    #[error("recording: {0}")]
    Recording(#[from] std::io::Error),
    #[error("{side} failed at frame {frame}: {source}")]
    Machine {
        side: &'static str,
        frame: u64,
        #[source]
        source: CoreError,
    },
    #[error("{channel:?} memory on {side} at frame {frame}: {reason}")]
    Memory {
        channel: Channel,
        side: &'static str,
        frame: u64,
        reason: &'static str,
    },
}

/// Run two fresh [`NativeSession`]s on the same verified bytes and inputs.
/// Supplies no firmware; use [`compare_with_firmware`] for named files.
/// Supply a newly opened, unread replay. Options are validated by each SDK load.
/// Stops at the first differing boundary, either shutdown or replay end.
/// Missing selected memory, invalid observations and emulator failures are errors,
/// never evidence of agreement or divergence.
pub fn compare<A: Emulator, B: Emulator>(
    replay: Replay,
    content: Content<'_>,
    channels: &[Channel],
    reference_options: &[(&str, &str)],
    candidate_options: &[(&str, &str)],
) -> Result<Comparison, Error> {
    compare_with_firmware::<A, B>(
        replay,
        content,
        channels,
        reference_options,
        candidate_options,
        &[],
        &[],
    )
}

/// Like [`compare`], with independent named firmware bytes for each side.
/// Each [`NativeSession::load`] validates only its own files.
/// Replay content identity does not cover firmware.
pub fn compare_with_firmware<A: Emulator, B: Emulator>(
    mut replay: Replay,
    content: Content<'_>,
    channels: &[Channel],
    reference_options: &[(&str, &str)],
    candidate_options: &[(&str, &str)],
    reference_firmware: &[(&str, &[u8])],
    candidate_firmware: &[(&str, &[u8])],
) -> Result<Comparison, Error> {
    if channels.is_empty() {
        return Err(Error::EmptySelection);
    }
    for (i, &channel) in channels.iter().enumerate() {
        if channels[..i].contains(&channel) {
            return Err(Error::Duplicate(channel));
        }
    }
    if replay.remaining_frames() != replay.frames() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "comparison requires a fresh recording",
        )
        .into());
    }
    replay.check_controllers(false)?;
    replay.check_content(content_id(match content {
        Content::None => None,
        Content::Bytes(bytes) => Some(bytes),
    })?)?;
    let rumble = channels.contains(&Channel::Rumble);
    let mut reference = Machine::<A>::load(
        "reference",
        content,
        reference_options,
        reference_firmware,
        rumble,
    )?;
    let mut candidate = Machine::<B>::load(
        "candidate",
        content,
        candidate_options,
        candidate_firmware,
        rumble,
    )?;
    let mut frame = 0;
    let mut input = Frame::default();
    loop {
        let mut left = reference.observe(frame, input)?;
        let mut right = candidate.observe(frame, input)?;
        let mut differences = Vec::new();
        for &channel in channels {
            let a = left.bytes(channel)?;
            let b = right.bytes(channel)?;
            if let Some(diff) = difference(channel, &a, &b) {
                differences.push(diff);
            }
        }
        let reference_shutdown = left.session.is_shutdown();
        let candidate_shutdown = right.session.is_shutdown();
        if !differences.is_empty()
            || reference_shutdown
            || candidate_shutdown
            || frame == replay.frames()
        {
            return Ok(Comparison {
                frame,
                input,
                reference_shutdown,
                candidate_shutdown,
                differences,
            });
        }
        input = Frame(replay.read_frame()?);
        frame += 1;
    }
}

struct Machine<E> {
    side: &'static str,
    session: NativeSession<E>,
    map: MemoryMap,
    capture: Capture,
    ram_sizes: [Option<usize>; 2],
}

impl<E: Emulator> Machine<E> {
    fn load(
        side: &'static str,
        content: Content<'_>,
        options: &[(&str, &str)],
        firmware: &[(&str, &[u8])],
        rumble: bool,
    ) -> Result<Self, Error> {
        let fail = |source| Error::Machine {
            side,
            frame: 0,
            source,
        };
        let session =
            NativeSession::<E>::load(Load::content(content).options(options).firmware(firmware))
                .map_err(fail)?;
        // NativeSession defers negotiation until the first step. Observe the
        // loaded mode now too, before that step can change it.
        let mut capture = Capture::with_rumble(rumble);
        if !capture.initial_mode(session.av_info()) {
            return Err(fail("invalid initial AV mode".into()));
        }
        Ok(Self {
            side,
            map: session.memory_map().map_err(fail)?,
            session,
            capture,
            ram_sizes: [None; 2],
        })
    }

    fn observe(&mut self, frame: u64, mut input: Frame) -> Result<Observation<'_, E>, Error> {
        let fail = |source| Error::Machine {
            side: self.side,
            frame,
            source,
        };
        if frame > 0 {
            self.capture.begin();
            self.session
                .step(&mut self.capture.host(&mut input))
                .map_err(fail)?;
        }
        Ok(Observation {
            frame,
            side: self.side,
            session: &self.session,
            memory: self.map.view(&self.session).map_err(fail)?,
            output: self.capture.finish().map_err(|e| fail(e.into()))?,
            ram_sizes: &mut self.ram_sizes,
        })
    }
}

struct Observation<'a, E> {
    frame: u64,
    side: &'static str,
    session: &'a NativeSession<E>,
    memory: MemoryView<'a, E>,
    output: Output<'a>,
    ram_sizes: &'a mut [Option<usize>; 2],
}

impl<E: Emulator> Observation<'_, E> {
    fn bytes(&mut self, channel: Channel) -> Result<Cow<'_, [u8]>, Error> {
        match channel {
            Channel::Video => Ok(Cow::Borrowed(self.output.video)),
            Channel::Audio => Ok(Cow::Borrowed(self.output.audio)),
            Channel::Rumble => Ok(Cow::Borrowed(self.output.rumble.expect("rumble selected"))),
            Channel::Av => Ok(Cow::Borrowed(self.output.av.expect("configured at load"))),
            _ => native_memory(self.session, &self.memory, channel, self.ram_sizes).map_err(
                |reason| Error::Memory {
                    side: self.side,
                    frame: self.frame,
                    channel,
                    reason,
                },
            ),
        }
    }
}

fn native_memory<'a, E: Emulator>(
    session: &'a NativeSession<E>,
    memory: &MemoryView<'a, E>,
    channel: Channel,
    ram_sizes: &mut [Option<usize>; 2],
) -> Result<Cow<'a, [u8]>, &'static str> {
    let ram = match channel {
        Channel::System => memory.system_ram(),
        Channel::Vram => memory.video_ram(),
        Channel::Save => RamView::Live(session.battery()),
        Channel::Rtc => RamView::Live(session.rtc()),
        _ => return Err("not a memory channel"),
    };
    check_memory_size(ram.len())?;
    // The SDK already fixes the battery and RTC allocation at load.
    if matches!(channel, Channel::System | Channel::Vram) {
        let size = &mut ram_sizes[usize::from(channel == Channel::Vram)];
        if *size.get_or_insert(ram.len()) != ram.len() {
            return Err("length changed since load");
        }
    }
    Ok(ram.bytes())
}

fn check_memory_size(size: usize) -> Result<(), &'static str> {
    if size == 0 {
        return Err("unavailable");
    }
    if size > 16 * 1024 * 1024 {
        return Err("exceeds 16 MiB");
    }
    Ok(())
}
