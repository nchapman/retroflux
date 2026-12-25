//! ES-DE 0b2897d, es-core/src/Sound.cpp: seven names in the `all` view,
//! shared WAVs by path and restart on repeat. RetroArch 69a4f0e also restarts
//! menu sounds (audio/audio_driver.c). We use one interruptible navigation
//! voice; absent theme sounds are silent rather than bundled substitutes.
#[cfg(feature = "theme-sounds")]
mod device;
#[cfg(feature = "theme-sounds")]
mod wav;
#[cfg(feature = "theme-sounds")]
mod worker;

use retroflux_theme::Element;
use std::path::Path;
use std::sync::Arc;

const EVENTS: [&str; 7] = [
    "systembrowse",
    "quicksysselect",
    "scroll",
    "back",
    "select",
    "launch",
    "favorite",
];

fn slot(event: &str) -> Option<usize> {
    EVENTS.iter().position(|&name| name == event)
}

#[derive(Default)]
pub(super) struct Sounds {
    paths: [Option<Arc<Path>>; EVENTS.len()],
    #[cfg(feature = "theme-sounds")]
    worker: Option<worker::Worker>,
    #[cfg(feature = "theme-sounds")]
    retiring: Option<std::thread::JoinHandle<()>>,
}

impl Sounds {
    pub(super) fn bind(&mut self, layers: &[Element]) {
        let mut paths = [None; EVENTS.len()];
        for e in layers {
            if e.kind == "sound"
                && let Some(i) = slot(&e.name)
            {
                paths[i] = e
                    .path("path")
                    .filter(|p| (1..=4096).contains(&p.as_os_str().len()));
            }
        }
        for (bound, path) in self.paths.iter_mut().zip(paths) {
            if bound.as_deref() != path {
                *bound = path.map(Arc::from);
            }
        }
    }

    pub(super) fn play(&mut self, event: &str) {
        #[cfg(feature = "theme-sounds")]
        if let Some(path) = slot(event).and_then(|i| self.paths[i].as_ref()) {
            if self.worker.is_none() {
                // Repeated focus changes must not pile up stalled readers.
                if self.retiring.as_ref().is_some_and(|t| !t.is_finished()) {
                    return;
                }
                self.retiring = None;
                self.worker = worker::Worker::start();
            }
            if let Some(worker) = &self.worker {
                worker.play(path.clone());
            }
        }
        #[cfg(not(feature = "theme-sounds"))]
        let _ = event;
    }

    pub(super) fn stop(&mut self) {
        #[cfg(feature = "theme-sounds")]
        if let Some(worker) = self.worker.take() {
            self.retiring = Some(worker.stop());
        }
    }
}

impl Drop for Sounds {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
