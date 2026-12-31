//! Read-only supervisor session. Only the power monitor calls `read`.
use std::ffi::OsStr;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use retroflux_frontend::menu::Battery;
use serde_json::Value;

#[cfg(test)]
mod tests;

const REQUEST: &[u8] = b"{\"v\":1,\"get\":\"battery\"}\n";
const TIMEOUT: Duration = Duration::from_millis(500);

pub struct Reader(Mutex<Option<UnixStream>>);

pub fn inherited() -> Option<Reader> {
    from_env(std::env::var_os("RETROFLUX_SESSION_FD").as_deref())
}

fn from_env(value: Option<&OsStr>) -> Option<Reader> {
    // Only absence selects the unsupervised host default. Invalid grants
    // disable the indicator rather than silently polling local hardware.
    let value = value?;
    let stream = value.to_str().and_then(take_stream);
    Some(Reader(Mutex::new(stream)))
}

#[allow(unsafe_code)]
fn take_stream(value: &str) -> Option<UnixStream> {
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let fd: RawFd = value.parse().ok()?;
    if fd <= 2 {
        return None;
    }
    let mut kind: libc::c_int = 0;
    let mut length = size_of_val(&kind) as libc::socklen_t;
    // SAFETY: Called once before SDL or workers start. These syscalls check
    // the raw number without borrowing or taking ownership of an invalid fd.
    // SO_TYPE writes at most the advertised size into a live integer.
    unsafe {
        if libc::fcntl(fd, libc::F_GETFD) != 0
            || libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&raw mut kind).cast(),
                &mut length,
            ) != 0
            || kind != libc::SOCK_STREAM
        {
            return None;
        }
        let mut peer: libc::sockaddr_storage = std::mem::zeroed();
        length = size_of_val(&peer) as libc::socklen_t;
        if libc::getpeername(fd, (&raw mut peer).cast(), &mut length) != 0
            || peer.ss_family as libc::c_int != libc::AF_UNIX
            || libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0
        {
            return None;
        }
        // The trusted supervisor transfers exclusive ownership of this
        // open, connected Unix stream to the child across exec.
        Some(UnixStream::from_raw_fd(fd))
    }
}

impl Reader {
    pub fn read(&self) -> Option<Battery> {
        let mut slot = self.0.lock().ok()?;
        // Restore the stream only after a complete, valid exchange. A late
        // response must never be mistaken for the next sample.
        let mut stream = slot.take()?;
        let sample = query(&mut stream)?;
        *slot = Some(stream);
        let battery = sample?;
        if std::env::var("RETROFLUX_LAUNCH_LOG").as_deref() == Ok("1") {
            let _ = writeln!(
                std::io::stderr(),
                "Battery: percent={} charging={}",
                battery.percent,
                battery.charging
            );
        }
        Some(battery)
    }
}

// Only a valid null response (Some(None)) keeps the connection open without a sample.
fn query(stream: &mut UnixStream) -> Option<Option<Battery>> {
    let deadline = Instant::now() + TIMEOUT;
    // Retry only unsent bytes, never the request, within the same deadline.
    let mut pending = REQUEST;
    while !pending.is_empty() {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_write_timeout(Some(remaining)).ok()?;
        match stream.write(pending) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => return None,
            Ok(n) => pending = &pending[n..],
        }
    }
    let mut line = [0; 256];
    let mut used = 0;
    while used < line.len() {
        let remaining = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(remaining)).ok()?;
        let n = match stream.read(&mut line[used..]) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => return None,
            Ok(n) => n,
        };
        if Instant::now() > deadline {
            return None;
        }
        let chunk = &line[used..used + n];
        used += n;
        if let Some(end) = chunk.iter().position(|&b| b == b'\n') {
            if end + 1 != n {
                return None;
            }
            let response: Value = serde_json::from_slice(&line[..used]).ok()?;
            if response.get("v")?.as_u64()? != 1 {
                return None;
            }
            let battery = response.get("battery")?;
            if battery.is_null() {
                return Some(None);
            }
            let percent = battery.get("percent")?.as_u64()?;
            let charging = battery.get("charging")?.as_bool()?;
            return (percent <= 100).then_some(Some(Battery {
                percent: percent as u8,
                charging,
            }));
        }
    }
    None
}
