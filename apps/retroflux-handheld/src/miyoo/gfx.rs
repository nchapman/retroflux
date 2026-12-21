//! Like Onion RetroArch f9e959f7, submit a blit while the last pan blocks.
//! The renderer owns one DMA surface; only completed page numbers and timing
//! cross the thread boundary. Join the pan worker before restoring the mode.
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
#[cfg(any(target_arch = "arm", test))]
use std::{thread, time::Instant};

use retroflux_frontend::AppResult;

#[cfg_attr(not(any(target_arch = "arm", test)), allow(dead_code))]
mod profile;
pub use profile::Submission;
use profile::{Blit, Profile};

#[cfg(target_arch = "arm")]
const PIXELS: usize = 640 * 480;
type Result<T> = std::result::Result<T, String>;

trait Panel {
    fn pixels(&mut self) -> &mut [u16];
    /// Return only after the hardware has stopped reading the source.
    fn blit(&mut self, page: u32, profile: bool) -> Result<Option<Blit>>;
    fn close(self: Box<Self>) -> Result<()>;
}

#[cfg_attr(not(any(target_arch = "arm", test)), allow(dead_code))]
struct Frame {
    page: u32,
    times: Option<(Submission, Blit)>,
}

#[derive(Default)]
struct Mailbox {
    // The target of the current or most recently completed pan. When a pan
    // is in flight its predecessor may still be visible. Only the third page
    // can be written. Withdraw any pending flip before reusing that page.
    target: u32,
    pending: Option<Frame>,
    replaced: usize,
    stop: bool,
}

impl Mailbox {
    fn acquire(&mut self) -> u32 {
        if let Some(old) = self.pending.take() {
            self.replaced += usize::from(old.times.is_some());
        }
        (self.target + 1) % 3
    }
}

pub struct Presenter {
    panel: Option<Box<dyn Panel>>,
    slot: Arc<Mutex<Mailbox>>,
    worker: Option<JoinHandle<Result<Profile>>>,
}

impl Presenter {
    pub fn open() -> AppResult<Self> {
        #[cfg(target_arch = "arm")]
        {
            let panel = hardware::Device::open()?;
            Self::start(panel, hardware::pan_worker()?)
        }
        #[cfg(not(target_arch = "arm"))]
        Err("MI_GFX requires the Mini Plus ARM build".into())
    }

    #[cfg(any(target_arch = "arm", test))]
    fn start(
        panel: impl Panel + 'static,
        mut pan: impl FnMut(u32) -> Result<()> + Send + 'static,
    ) -> AppResult<Self> {
        let slot = Arc::new(Mutex::new(Mailbox::default()));
        let shared = slot.clone();
        let worker = thread::Builder::new()
            .name("miyoo-flip".into())
            .spawn(move || {
                let mut timing = Profile::default();
                loop {
                    let frame = {
                        let mut slot = shared.lock().unwrap();
                        let Some(frame) = slot.pending.take() else {
                            if slot.stop {
                                return Ok(timing);
                            }
                            drop(slot);
                            thread::park();
                            continue;
                        };
                        slot.target = frame.page;
                        frame
                    };
                    let start = frame.times.as_ref().map(|_| Instant::now());
                    pan(frame.page)?;
                    if let (Some((submission, blit)), Some(start)) = (frame.times, start) {
                        timing.record(submission, blit, start, Instant::now());
                    } else {
                        timing.break_interval();
                    }
                }
            })?;
        Ok(Self {
            panel: Some(Box::new(panel)),
            slot,
            worker: Some(worker),
        })
    }

    pub fn pixels(&mut self) -> AppResult<&mut [u16]> {
        let panel = self.panel.as_mut().ok_or("MI_GFX stopped")?;
        Ok(panel.pixels())
    }

    pub fn submit(&mut self, times: Option<Submission>) -> AppResult<()> {
        let worker = self.worker.as_ref().ok_or("MI_GFX stopped")?;
        if worker.is_finished() {
            self.finish(false)?;
            return Err("MI_GFX stopped".into());
        }
        let page = self.slot.lock().unwrap().acquire();
        let panel = self.panel.as_mut().ok_or("MI_GFX stopped")?;
        let stages = match panel.blit(page, times.is_some()) {
            Ok(stages) => stages,
            Err(cause) => {
                // A failed fence leaves DMA ownership uncertain. Never hand
                // the source mapping back to the renderer, even on retry.
                return match self.finish(false) {
                    Ok(()) => Err(cause.into()),
                    Err(cleanup) => Err(format!("{cause}; {cleanup}").into()),
                };
            }
        };
        self.slot.lock().unwrap().pending = Some(Frame {
            page,
            times: times.zip(stages),
        });
        worker.thread().unpark();
        Ok(())
    }

    pub fn finish(&mut self, report: bool) -> AppResult<()> {
        if let Some(worker) = self.worker.take() {
            self.slot.lock().unwrap().stop = true;
            worker.thread().unpark();
            let result = worker
                .join()
                .unwrap_or_else(|_| Err("MI_GFX worker panicked".into()));
            let cleanup = self.panel.take().unwrap().close();
            let timing = match (result, cleanup) {
                (Err(cause), Err(cleanup)) => return Err(format!("{cause}; {cleanup}").into()),
                (result, Ok(())) => result?,
                (Ok(_), Err(cleanup)) => return Err(cleanup.into()),
            };
            if report {
                eprintln!(
                    "Video MI_GFX: {} replaced",
                    self.slot.lock().unwrap().replaced
                );
                timing.report(std::env::var_os("RETROFLUX_MIYOO_TRACE").as_deref());
            }
        }
        Ok(())
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        if let Err(err) = self.finish(false) {
            eprintln!("MI_GFX shutdown: {err}");
        }
    }
}

#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(test)]
mod tests;
