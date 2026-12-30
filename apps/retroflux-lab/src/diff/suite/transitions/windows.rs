//! Checkpoints count completed steps. A window contains (at, end].
use retroflux_libretro::MemoryRegion;

use super::{AppResult, ArgMatches, Channel, Frame, Route, Summary, step};

const MAX_CHECKPOINTS: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Window {
    pub at: u64,
    pub end: u64,
}

impl Route<'_> {
    pub(super) fn windows(&self, args: &ArgMatches) -> AppResult<Vec<Window>> {
        let length = *args.get_one::<u64>("replay-length").unwrap();
        if args.get_flag("discover-save-change") {
            return Ok(self.discover(length)?.into_iter().collect());
        }
        let live = self.live_frames();
        let window = |at: u64| Window {
            at,
            end: live.min(at.saturating_add(length)),
        };
        if let Some(steps) = args.get_many::<u64>("checkpoint") {
            if steps.len() > MAX_CHECKPOINTS {
                return Err(format!("at most {MAX_CHECKPOINTS} checkpoints allowed").into());
            }
            // Keep invalid endpoints: report each without dropping valid siblings.
            return Ok(steps.copied().map(window).collect());
        }
        Ok(if live < 2 {
            vec![]
        } else {
            vec![window(live / 2)]
        })
    }

    // Stop at the first persistent memory change, not a motor change.
    // A later step may change the bytes back again.
    fn discover(&self, length: u64) -> AppResult<Option<Window>> {
        let mut recording = self.open()?;
        let channels = self.probe_channels(vec![
            Channel::Memory(MemoryRegion::SaveRam),
            Channel::Memory(MemoryRegion::Rtc),
        ]);
        let (mut peer, initial) = self.start(self.candidate, "candidate", &recording, &channels)?;
        let validate = |observation: &Summary, frame| -> AppResult<()> {
            if let Some((index, reason)) = &observation.invalid {
                return Err(format!(
                    "invalid {} memory at frame {frame}: {reason}",
                    channels[*index].name()
                )
                .into());
            }
            if observation.shutdown {
                return Err(format!("shutdown during discovery at frame {frame}").into());
            }
            if observation.unavailable != initial.unavailable {
                return Err(
                    format!("save RAM or RTC availability changed at frame {frame}").into(),
                );
            }
            Ok(())
        };
        validate(&initial, 0)?;
        let mut window = None;
        for frame in 1..=self.live_frames() {
            let observation = step(&mut peer, frame, Frame(recording.read_frame()?))?;
            validate(&observation, frame)?;
            if observation.hashes[..2] != initial.hashes[..2] {
                window = Some(Window {
                    at: frame.saturating_sub(length),
                    end: frame,
                });
                break;
            }
        }
        peer.close()?;
        Ok(window)
    }
}
