//! Onion-only presentation worker. Like Onion's RetroArch patch f9e959f7,
//! rotate through three pages, but keep blit, fence and pan on one thread.
//! Only ordinary RGB565 frames cross the thread boundary.
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
#[cfg(any(target_arch = "arm", test))]
use std::time::Instant;
#[cfg(any(target_arch = "arm", test))]
use std::{sync::mpsc, thread};

use retroflux_frontend::AppResult;

// The presentation worker only runs on ARM and in host tests.
#[cfg_attr(not(any(target_arch = "arm", test)), allow(dead_code))]
mod profile;
#[cfg(any(target_arch = "arm", test))]
use profile::Blit;
use profile::Profile;
pub use profile::Submission;

const PIXELS: usize = 640 * 480;
type Result<T> = std::result::Result<T, String>;

#[cfg(any(target_arch = "arm", test))]
trait Panel {
    fn blit(&mut self, page: u32, pixels: &[u16], profile: bool) -> Result<Option<Blit>>;
    fn pan(&mut self, page: u32) -> Result<()>;
    fn close(self) -> Result<()>;
}

struct Frame {
    pixels: Vec<u16>,
    times: Option<Submission>,
}

#[derive(Default)]
struct Mailbox {
    pending: Option<Frame>,
    spare: Vec<u16>,
    replaced: usize,
    stop: bool,
}

impl Mailbox {
    fn submit(&mut self, pixels: &mut Vec<u16>, times: Option<Submission>) {
        // Never queue stale frames behind a slow pan. Keep a spare allocation
        // so that the producer, worker and mailbox each own one frame.
        if let Some(old) = self.pending.take() {
            self.replaced += usize::from(old.times.is_some());
            self.spare = old.pixels;
        }
        let next = std::mem::take(&mut self.spare);
        let pixels = std::mem::replace(pixels, next);
        self.pending = Some(Frame { pixels, times });
    }
}

pub struct Presenter {
    slot: Arc<Mutex<Mailbox>>,
    worker: Option<JoinHandle<Result<Profile>>>,
}

impl Presenter {
    pub fn open() -> AppResult<Self> {
        #[cfg(target_arch = "arm")]
        return Self::start(hardware::Device::open);
        #[cfg(not(target_arch = "arm"))]
        Err("MI_GFX requires the Mini Plus ARM build".into())
    }

    #[cfg(any(target_arch = "arm", test))]
    fn start<P: Panel>(open: impl FnOnce() -> Result<P> + Send + 'static) -> AppResult<Self> {
        let slot = Arc::new(Mutex::new(Mailbox::default()));
        let shared = slot.clone();
        let (ready, init) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("miyoo-flip".into())
            .spawn(move || {
                let mut panel = open()?;
                let _ = ready.send(());
                match (present(&mut panel, &shared), panel.close()) {
                    (Err(cause), Err(cleanup)) => Err(format!("{cause}; {cleanup}")),
                    (result, Ok(())) => result,
                    (Ok(_), Err(cleanup)) => Err(cleanup),
                }
            })?;
        let mut presenter = Self {
            slot,
            worker: Some(worker),
        };
        if init.recv().is_err() {
            presenter.finish(false)?;
            return Err("MI_GFX initialization failed".into());
        }
        Ok(presenter)
    }

    pub fn submit(&mut self, pixels: &mut Vec<u16>, times: Option<Submission>) -> AppResult<()> {
        let worker = self.worker.as_ref().ok_or("MI_GFX stopped")?;
        if worker.is_finished() {
            self.finish(false)?;
            return Err("MI_GFX stopped".into());
        }
        self.slot.lock().unwrap().submit(pixels, times);
        worker.thread().unpark();
        pixels.resize(PIXELS, 0);
        Ok(())
    }

    pub fn finish(&mut self, report: bool) -> AppResult<()> {
        if let Some(worker) = self.worker.take() {
            self.slot.lock().unwrap().stop = true;
            worker.thread().unpark();
            let timing = worker.join().map_err(|_| "MI_GFX worker panicked")??;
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

#[cfg(any(target_arch = "arm", test))]
fn present(panel: &mut impl Panel, shared: &Mutex<Mailbox>) -> Result<Profile> {
    let mut timing = Profile::default();
    let mut page = 1;
    let mut spare = Vec::new();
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
            slot.spare = spare;
            frame
        };
        let stages = panel.blit(page, &frame.pixels, frame.times.is_some())?;
        panel.pan(page)?;
        if let (Some(submission), Some(blit)) = (frame.times, stages) {
            timing.record(submission, blit, Instant::now());
        } else {
            timing.break_interval();
        }
        spare = frame.pixels;
        page = (page + 1) % 3;
    }
}

#[cfg(target_arch = "arm")]
mod hardware;
#[cfg(test)]
mod tests;
