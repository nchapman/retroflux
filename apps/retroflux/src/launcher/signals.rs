//! Quit cleanly when the system or a terminal asks the process to stop, so the
//! running game is saved.
use nix::sys::signal::{SigSet, Signal, raise};

pub struct Signals(SigSet);

impl Signals {
    /// Hold the signals back for `on_quit`. Threads inherit this, so call it
    /// before starting any: one without it would still end the process.
    pub fn hold() -> std::io::Result<Self> {
        let mut signals = SigSet::empty();
        for signal in [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP] {
            signals.add(signal);
        }
        signals.thread_block()?;
        Ok(Self(signals))
    }

    /// The first signal asks for a clean exit. Another one stops waiting for it.
    pub fn on_quit(self, quit: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                if self.0.wait().is_ok() {
                    quit();
                    if let Ok(signal) = self.0.wait() {
                        // End as if it had never been held back, without exit
                        // handlers that could wait for a stuck emulator.
                        let _ = self.0.thread_unblock();
                        let _ = raise(signal);
                    }
                }
            })?;
        Ok(())
    }
}
