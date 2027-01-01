//! Supervised lifecycle transitions over a private stream. No device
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
type Preparation = (Option<String>, retroflux_handheld::Barrier);

#[derive(Clone, Copy)]
enum Stage {
    Sleep { idle_since: Option<Instant> },
    Warm { disk: bool },
    Deep,
}

enum Event {
    Heartbeat {
        warning: Option<Warning>,
        ack: SyncSender<()>,
    },
    RestoreLive {
        user_wake: bool,
        ack: SyncSender<()>,
    },
    Prepare {
        stage: Stage,
        reply: SyncSender<Option<Preparation>>,
    },
    Restore {
        user_wake: bool,
    },
    Close,
}

struct Warning {
    percent: u8,
    shutdown_pending: bool,
}

// Optional metadata cannot invalidate the heartbeat or authorize a close.
fn warning(response: &serde_json::Value) -> Option<Warning> {
    let percent = response.get("low_battery")?.as_u64()?;
    let shutdown_pending = match response.get("shutdown_pending") {
        Some(value) => value.as_bool()?,
        None => false,
    };
    if percent > 24 || (shutdown_pending && percent > 5) {
        return None;
    }
    Some(Warning {
        percent: percent as u8,
        shutdown_pending,
    })
}

struct Restoring {
    end: Instant,
    user_wake: bool,
    ack: Option<SyncSender<()>>,
}

pub struct Client {
    events: Receiver<Event>,
    input: SyncSender<()>,
    last_input: Instant,
    restoring: Option<Restoring>,
}

impl Client {
    pub fn start(
        stream: UnixStream,
        standalone: bool,
        wake: impl Fn() + Send + 'static,
    ) -> AppResult<Self> {
        let (input, activity) = mpsc::sync_channel(1);
        // A second stage requires a reply to the first. Leave room for cancellation.
        let (tx, events) = mpsc::sync_channel(2);
        std::thread::Builder::new()
            .name("power-trial".into())
            .spawn(move || {
                let _ = run(
                    stream,
                    standalone,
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

    pub fn waiting_for_release(&self) -> bool {
        self.restoring.is_some()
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
                Ok(Event::Prepare { stage, reply }) => {
                    let barrier = match stage {
                        _ if !ready => None,
                        Stage::Sleep {
                            idle_since: Some(since),
                        } if this.last_input > since || !neutral() => None,
                        Stage::Sleep { .. } => host.prepare_sleep().map(|r| (None, r)),
                        Stage::Warm { disk: false } => host.begin_doze().map(|r| (None, r)),
                        Stage::Warm { disk: true } => host
                            .begin_durable_doze()
                            .map(|(selection, r)| (Some(selection), r)),
                        Stage::Deep => host.deepen_doze().map(|r| (None, r)),
                    };
                    let _ = reply.send(barrier);
                    return Ok(true);
                }
                Ok(Event::Heartbeat { warning, ack }) => {
                    let _ = ack.send(());
                    if let Some(warning) = warning.filter(|_| !host.inhibited()) {
                        host.app
                            .warn_low_battery(warning.percent, warning.shutdown_pending);
                        host.dirty = true;
                    }
                    return Ok(true);
                }
                Ok(Event::RestoreLive { user_wake, ack }) => {
                    this.restoring = Some(Restoring {
                        end: Instant::now() + Duration::from_secs(30),
                        user_wake,
                        ack: Some(ack),
                    });
                }
                Ok(Event::Restore { user_wake }) => {
                    this.restoring = Some(Restoring {
                        end: Instant::now() + Duration::from_secs(5),
                        user_wake,
                        ack: None,
                    });
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(true),
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("Lost lifecycle session".into());
                }
            }
        }
        let restore = this.restoring.as_ref().expect("terminal event");
        if host.inhibited() || restore.ack.is_some() {
            if Instant::now() >= restore.end {
                return Err("Display or neutral controls unavailable after power trial".into());
            }
            if !ready || !neutral() {
                return Ok(true);
            }
        }
        if host.inhibited() {
            if restore.user_wake {
                host.wake_doze();
                if host.inhibited() {
                    return Err("Cannot rearm Power while playback is inhibited".into());
                }
            } else {
                host.restore();
            }
        }
        if let Some(ack) = this.restoring.take().and_then(|restore| restore.ack) {
            let _ = ack.send(());
        } else {
            *client = None;
        }
        Ok(true)
    }
}

fn run(
    mut stream: UnixStream,
    standalone: bool,
    timer: impl FnOnce(Duration, bool) -> Option<Instant>,
    notify: impl Fn(Event) -> Option<()>,
) -> Option<()> {
    let arm = exchange(&mut stream, b"{\"v\":1,\"op\":\"hello\"}\n", IO)?;
    if arm.get("op")? == "watch-live" {
        return live(&mut stream, standalone, notify);
    }
    if arm.get("op")? == "watch" {
        return button(&mut stream, notify);
    }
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
    let stage = Stage::Sleep {
        idle_since: (reason == "idle").then_some(since),
    };
    checkpoint(&mut stream, stage, &notify, 1, false)?;
    notify(Event::Restore { user_wake: false })
}

fn button(stream: &mut UnixStream, notify: impl Fn(Event) -> Option<()>) -> Option<()> {
    let request = exchange(
        stream,
        b"{\"v\":1,\"op\":\"listening\"}\n",
        Duration::from_secs(68),
    )?;
    if request.get("id")?.as_u64()? != 1 {
        return None;
    }
    match request.get("op")?.as_str()? {
        "done" => return notify(Event::Restore { user_wake: false }),
        "doze" => (),
        _ => return None,
    }
    let response = match checkpoint(stream, Stage::Warm { disk: false }, &notify, 1, false)? {
        Response::Deepen => checkpoint(stream, Stage::Deep, &notify, 1, false)?,
        response => response,
    };
    notify(Event::Restore {
        user_wake: matches!(response, Response::Wake),
    })
}

// Re-arm only after the SDL thread has finished restoring input. A live
// heartbeat proves that thread is responsive, not just the socket worker.
fn live(
    stream: &mut UnixStream,
    standalone: bool,
    notify: impl Fn(Event) -> Option<()>,
) -> Option<()> {
    for id in 1..=u64::MAX {
        let request = wait_live(stream, &notify, id, "listening")?;
        match request.get("op")?.as_str()? {
            "close" => return notify(Event::Close),
            "doze" => (),
            _ => return None,
        }
        let disk = standalone && request.get("disk").and_then(|v| v.as_bool()) == Some(true);
        let response = match checkpoint(stream, Stage::Warm { disk }, &notify, id, true)? {
            Response::Deepen => checkpoint(stream, Stage::Deep, &notify, id, true)?,
            response => response,
        };
        if matches!(response, Response::Close) {
            return if disk { notify(Event::Close) } else { None };
        }
        let start = Instant::now();
        let (ack, restored) = mpsc::sync_channel(1);
        notify(Event::RestoreLive {
            user_wake: matches!(response, Response::Wake),
            ack,
        })?;
        restored.recv_timeout(Duration::from_secs(33)).ok()?;
        eprintln!("Power: input ready after restore in {:?}", start.elapsed());
    }
    None
}

fn wait_live(
    stream: &mut UnixStream,
    notify: &impl Fn(Event) -> Option<()>,
    id: u64,
    mut op: &str,
) -> Option<serde_json::Value> {
    loop {
        let line = format!("{{\"v\":1,\"op\":\"{op}\",\"id\":{id}}}\n");
        let response = exchange(stream, line.as_bytes(), Duration::from_secs(45))?;
        if response.get("id")?.as_u64()? != id {
            return None;
        }
        if response.get("op")? != "heartbeat" {
            return Some(response);
        }
        let (ack, alive) = mpsc::sync_channel(1);
        notify(Event::Heartbeat {
            warning: warning(&response),
            ack,
        })?;
        alive.recv_timeout(Duration::from_secs(5)).ok()?;
        op = "listening";
    }
}

enum Response {
    Cancel,
    Wake,
    Deepen,
    Close,
}

fn checkpoint(
    stream: &mut UnixStream,
    stage: Stage,
    notify: &impl Fn(Event) -> Option<()>,
    id: u64,
    live: bool,
) -> Option<Response> {
    // Leave time for the second barrier and recovery before the independent
    // ten-second backlight guard. No timeout can authorize automatic play.
    let (budget, timeout) = match stage {
        Stage::Sleep { .. } => (CHECKPOINT, IO),
        Stage::Warm { .. } => (Duration::from_secs(8), Duration::from_secs(12)),
        Stage::Deep => (Duration::from_secs(1), Duration::from_secs(7)),
    };
    let (reply, result) = mpsc::sync_channel(1);
    let end = Instant::now() + budget;
    notify(Event::Prepare { stage, reply })?;
    let (outcome, selection) = outcome(result, end);
    let ok = outcome == "prepared";
    let op = if ok && matches!(stage, Stage::Warm { .. }) {
        "quiet"
    } else {
        outcome
    };
    let line = if op == "quiet" && matches!(stage, Stage::Warm { disk: true }) {
        let value = serde_json::to_string(&selection?).ok()?;
        format!(r#"{{"v":1,"op":"quiet","id":{id},"sleep_resume":{value}}}"#) + "\n"
    } else {
        format!("{{\"v\":1,\"op\":\"{op}\",\"id\":{id}}}\n")
    };
    let prepared_live = live && ok && matches!(stage, Stage::Deep);
    let response = if prepared_live {
        wait_live(stream, notify, id, op)?
    } else {
        exchange(stream, line.as_bytes(), timeout)?
    };
    if response.get("id")?.as_u64()? != id {
        return None;
    }
    match response.get("op")?.as_str()? {
        "cancel" => Some(Response::Cancel),
        "close" if prepared_live => Some(Response::Close),
        "wake" if ok => Some(Response::Wake),
        "prepare" if ok && matches!(stage, Stage::Warm { .. }) => Some(Response::Deepen),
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

fn outcome(reply: Receiver<Option<Preparation>>, end: Instant) -> (&'static str, Option<String>) {
    let remaining = || end.saturating_duration_since(Instant::now());
    match reply.recv_timeout(remaining()) {
        Ok(None) => ("busy", None),
        Ok(Some((selection, barrier))) => match barrier.recv_timeout(remaining()) {
            Ok(Ok(())) if Instant::now() < end => ("prepared", selection),
            Ok(Err(error)) => {
                eprintln!("Power checkpoint failed: {error}");
                ("failed", None)
            }
            _ => ("failed", None),
        },
        Err(_) => ("failed", None),
    }
}
