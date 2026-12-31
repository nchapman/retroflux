//! One simulated lifecycle transition per inherited stream. No device
//! operations, no implicit retries, and no blocking I/O on the SDL thread.
#[cfg(test)]
mod tests;

use crate::session::exchange;
use retroflux_frontend::{AppResult, Launch, playback::Game};
use retroflux_handheld::Session;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

const IO: Duration = Duration::from_secs(2);
const CHECKPOINT: Duration = Duration::from_millis(2500);
type Barrier = Receiver<Result<(), String>>;

enum Event {
    Prepare {
        idle_since: Option<Instant>,
        reply: SyncSender<Option<Barrier>>,
    },
    Restore,
    Close,
}

pub struct Client {
    events: Receiver<Event>,
    input: SyncSender<()>,
    last_input: Instant,
    restoring: Option<Instant>,
}

impl Client {
    pub fn start(stream: UnixStream, wake: impl Fn() + Send + 'static) -> AppResult<Self> {
        let (input, activity) = mpsc::sync_channel(1);
        // Only Prepare and one terminal event can be queued.
        let (tx, events) = mpsc::sync_channel(2);
        std::thread::Builder::new()
            .name("power-trial".into())
            .spawn(move || {
                let _ = run(
                    stream,
                    |delay, idle| wait(&activity, delay, idle),
                    |event| {
                        tx.send(event).ok()?;
                        wake();
                        Some(())
                    },
                );
                drop(tx);
                wake();
            })?;
        Ok(Self {
            events,
            input,
            last_input: Instant::now(),
            restoring: None,
        })
    }

    pub fn interaction(&mut self) {
        self.last_input = Instant::now();
        let _ = self.input.try_send(());
    }

    /// Service after draining SDL input, including when unfocused. A protocol
    /// error or lost peer exits via Application::shutdown, never via Resume.
    pub fn service(
        client: &mut Option<Self>,
        host: &mut Session<impl Fn(Launch) -> Result<Game, String>>,
        ready: bool,
        neutral: impl FnOnce() -> bool,
    ) -> AppResult<bool> {
        let Some(this) = client else { return Ok(true) };
        if this.restoring.is_none() {
            match this.events.try_recv() {
                Ok(Event::Close) => return Ok(false),
                Ok(Event::Prepare { idle_since, reply }) => {
                    let idle = idle_since.is_none_or(|since| this.last_input <= since && neutral());
                    let barrier = if ready && idle {
                        host.prepare_sleep()
                    } else {
                        None
                    };
                    let _ = reply.send(barrier);
                    return Ok(true);
                }
                Ok(Event::Restore) => {
                    this.restoring = Some(Instant::now() + Duration::from_secs(5))
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(true),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Lost lifecycle session".into());
                }
            }
        }
        if !host.inhibited() {
            *client = None;
        } else if this.restoring.is_some_and(|end| Instant::now() >= end) {
            return Err("Display or neutral controls unavailable after power trial".into());
        } else if ready && neutral() {
            host.restore();
            *client = None;
        }
        Ok(true)
    }
}

fn run(
    mut stream: UnixStream,
    timer: impl FnOnce(Duration, bool) -> Option<Instant>,
    notify: impl Fn(Event) -> Option<()>,
) -> Option<()> {
    let arm = exchange(&mut stream, b"{\"v\":1,\"op\":\"hello\"}\n", IO)?;
    let seconds = arm.get("seconds")?.as_u64()?;
    let reason = arm.get("reason")?.as_str()?;
    if arm.get("op")? != "arm"
        || !(1..=60).contains(&seconds)
        || !matches!(reason, "idle" | "tap" | "hold")
    {
        return None;
    }
    let since = timer(Duration::from_secs(seconds), reason == "idle")?;
    let request = exchange(&mut stream, b"{\"v\":1,\"op\":\"due\"}\n", IO)?;
    if request.get("id")?.as_u64()? != 1 {
        return None;
    }
    if reason == "hold" {
        return if request.get("op")? == "close" {
            notify(Event::Close)
        } else {
            None
        };
    }
    if request.get("op")? != "prepare" || request.get("timeout_ms")?.as_u64()? != 3000 {
        return None;
    }
    let (reply, result) = mpsc::sync_channel(1);
    let end = Instant::now() + CHECKPOINT;
    notify(Event::Prepare {
        idle_since: (reason == "idle").then_some(since),
        reply,
    })?;
    let op = outcome(result, end);
    let line = format!("{{\"v\":1,\"op\":\"{op}\",\"id\":1}}\n");
    let response = exchange(&mut stream, line.as_bytes(), IO)?;
    if response.get("id")?.as_u64()? != 1 {
        return None;
    }
    match response.get("op")?.as_str()? {
        "cancel" => notify(Event::Restore),
        "wake" if op == "prepared" => notify(Event::Restore),
        _ => None,
    }
}

fn wait(activity: &Receiver<()>, interval: Duration, idle: bool) -> Option<Instant> {
    let mut since = Instant::now();
    // Reserve teardown time before the supervisor's 90-second watchdog,
    // even if continuous input prevents the idle interval from elapsing.
    let end = since + Duration::from_secs(69);
    loop {
        let now = Instant::now();
        if now >= end {
            return None;
        }
        let remaining = (since + interval).saturating_duration_since(now);
        if remaining.is_zero() {
            return Some(since);
        }
        match activity.recv_timeout(remaining.min(end - now)) {
            Ok(()) if idle => since = Instant::now(),
            Ok(()) => (),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn outcome(reply: Receiver<Option<Barrier>>, end: Instant) -> &'static str {
    let remaining = || end.saturating_duration_since(Instant::now());
    match reply.recv_timeout(remaining()) {
        Ok(None) => "busy",
        Ok(Some(barrier)) => match barrier.recv_timeout(remaining()) {
            Ok(Ok(())) if Instant::now() < end => "prepared",
            Ok(Err(error)) => {
                eprintln!("Power checkpoint failed: {error}");
                "failed"
            }
            _ => "failed",
        },
        Err(_) => "failed",
    }
}
