//! Private supervisor session shared by the battery and device control workers.
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use retroflux_frontend::menu::Battery;
use serde_json::Value;

#[cfg(test)]
mod tests;

const BATTERY_REQUEST: &[u8] = b"{\"v\":1,\"get\":\"battery\"}\n";
const TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct Reader {
    connection: Arc<Mutex<Option<Connection>>>,
    pub identity: Option<(String, String)>,
    pub has_brightness: bool,
    pub live_brightness: bool,
    pub has_speaker_volume: bool,
    pub live_volume: bool,
}

struct Connection {
    stream: UnixStream,
    brightness_id: u64,
    volume_id: u64,
}

pub fn inherited() -> Option<Reader> {
    from_env(
        std::env::var_os("RETROFLUX_SESSION_FD").as_deref(),
        std::env::var_os("RETROFLUX_SESSION_BRIGHTNESS").as_deref(),
        std::env::var_os("RETROFLUX_SESSION_SPEAKER_VOLUME").as_deref(),
        std::env::var_os("RETROFLUX_SESSION_MODEL")
            .as_deref()
            .zip(std::env::var_os("RETROFLUX_SESSION_FIRMWARE").as_deref()),
    )
}

fn from_env(
    value: Option<&OsStr>,
    brightness: Option<&OsStr>,
    speaker_volume: Option<&OsStr>,
    labels: Option<(&OsStr, &OsStr)>,
) -> Option<Reader> {
    // Only absence selects the unsupervised host default. Invalid grants
    // disable the indicator rather than silently polling local hardware.
    let value = value?;
    let connection = value
        .to_str()
        .and_then(take_stream)
        .map(|stream| Connection {
            stream,
            brightness_id: 0,
            volume_id: 0,
        });
    let identity = connection
        .as_ref()
        .and(labels)
        .and_then(|(model, firmware)| Some((label(model)?, label(firmware)?)));
    let live_brightness = connection.is_some() && brightness == Some(OsStr::new("live"));
    let live_volume = connection.is_some() && speaker_volume == Some(OsStr::new("live"));
    Some(Reader {
        identity,
        live_volume,
        live_brightness,
        has_brightness: live_brightness
            || (connection.is_some() && brightness == Some(OsStr::new("1"))),
        has_speaker_volume: live_volume
            || (connection.is_some() && speaker_volume == Some(OsStr::new("1"))),
        connection: Arc::new(Mutex::new(connection)),
    })
}

// Session labels are display data only. Never use them to select hardware.
fn label(value: &OsStr) -> Option<String> {
    let text = value.to_str()?;
    (text.len() <= 48
        && !text.trim().is_empty()
        && text.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
    .then(|| text.trim().to_owned())
}

#[allow(unsafe_code)]
pub(super) fn take_stream(value: &str) -> Option<UnixStream> {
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
    // Serialize whole exchanges, restoring the connection only for valid
    // replies (including null). A late reply must not become the next sample.
    fn exchange<T>(&self, request: impl FnOnce(&mut Connection) -> Option<Option<T>>) -> Option<T> {
        let mut slot = self.connection.lock().ok()?;
        let mut connection = slot.take()?;
        let sample = request(&mut connection)?;
        *slot = Some(connection);
        sample
    }

    pub fn battery(&self) -> Option<Battery> {
        self.exchange(|connection| {
            battery_snapshot(&query(&mut connection.stream, BATTERY_REQUEST)?)
        })
    }

    pub fn brightness(&self, requested: Option<u8>) -> Option<(u8, u8)> {
        if !self.has_brightness {
            return None;
        }
        self.exchange(|connection| {
            let id = connection.brightness_id.checked_add(1)?;
            connection.brightness_id = id;
            let request = match requested {
                None => format!("{{\"v\":1,\"id\":{id},\"get\":\"brightness\"}}\n"),
                Some(level) => {
                    format!("{{\"v\":1,\"id\":{id},\"set\":\"brightness\",\"level\":{level}}}\n")
                }
            };
            let response = query(&mut connection.stream, request.as_bytes())?;
            if response.get("id")?.as_u64()? != id {
                return None;
            }
            let brightness = response.get("brightness")?;
            if brightness.is_null() {
                return Some(None);
            }
            let (level, max) = confirmed_level(brightness, requested)?;
            if std::env::var("RETROFLUX_LAUNCH_LOG").as_deref() == Ok("1") {
                let _ = writeln!(std::io::stderr(), "Brightness: level={level} max={max}");
            }
            Some(Some((level, max)))
        })
    }

    pub fn speaker_volume(&self, requested: Option<u8>) -> Option<(u8, u8, bool)> {
        if !self.has_speaker_volume {
            return None;
        }
        self.exchange(|connection| {
            let id = connection.volume_id.checked_add(1)?;
            connection.volume_id = id;
            let request = match requested {
                None => format!("{{\"v\":1,\"id\":{id},\"get\":\"volume\",\"output\":\"speaker\"}}\n"),
                Some(level) => format!("{{\"v\":1,\"id\":{id},\"set\":\"volume\",\"output\":\"speaker\",\"level\":{level}}}\n"),
            };
            let response = query(&mut connection.stream, request.as_bytes())?;
            if response.get("id")?.as_u64()? != id {
                return None;
            }
            let volume = response.get("volume")?;
            if volume.is_null() {
                return Some(None);
            }
            if volume.get("output")?.as_str()? != "speaker" {
                return None;
            }
            let (level, max) = confirmed_level(volume, requested)?;
            let muted = volume.get("muted")?.as_bool()?;
            if std::env::var("RETROFLUX_LAUNCH_LOG").as_deref() == Ok("1") {
                let _ = writeln!(std::io::stderr(), "Speaker volume: level={level} max={max} muted={muted}");
            }
            Some(Some((level, max, muted)))
        })
    }
}

// The same v1 snapshot travels over either transport. A null reading is
// recoverable; malformed data ends only the affected stream.
fn battery_snapshot(response: &Value) -> Option<Option<Battery>> {
    if response.get("v")?.as_u64()? != 1 {
        return None;
    }
    let value = response.get("battery")?;
    if value.is_null() {
        return Some(None);
    }
    let percent = value.get("percent")?.as_u64()?;
    let charging = value.get("charging")?.as_bool()?;
    if percent > 100 {
        return None;
    }
    if std::env::var("RETROFLUX_LAUNCH_LOG").as_deref() == Ok("1") {
        let _ = writeln!(
            std::io::stderr(),
            "Battery: percent={percent} charging={charging}"
        );
    }
    Some(Some(Battery {
        percent: percent as u8,
        charging,
    }))
}

pub struct BatteryFeed {
    socket: UnixStream,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl BatteryFeed {
    pub fn start(
        socket: UnixStream,
        mut publish: impl FnMut(Option<Battery>) + Send + 'static,
    ) -> io::Result<Self> {
        let mut input = BufReader::new(socket.try_clone()?);
        let worker = std::thread::Builder::new()
            .name("battery-events".into())
            .spawn(move || {
                while let Some(sample) = next_battery(&mut input) {
                    publish(sample);
                }
                publish(None);
            })?;
        Ok(Self {
            socket,
            worker: Some(worker),
        })
    }
}

impl Drop for BatteryFeed {
    fn drop(&mut self) {
        // Unblock an idle reader and retire its event sender before SDL exits.
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn next_battery(reader: &mut impl BufRead) -> Option<Option<Battery>> {
    let mut line = Vec::new();
    reader.take(256).read_until(b'\n', &mut line).ok()?;
    if !line.ends_with(b"\n") {
        return None;
    }
    battery_snapshot(&serde_json::from_slice(&line).ok()?)
}

fn confirmed_level(sample: &Value, requested: Option<u8>) -> Option<(u8, u8)> {
    let level = u8::try_from(sample.get("level")?.as_u64()?).ok()?;
    let max = u8::try_from(sample.get("max")?.as_u64()?).ok()?;
    (max > 0 && level <= max && requested.is_none_or(|target| level == target))
        .then_some((level, max))
}

fn query(stream: &mut UnixStream, pending: &[u8]) -> Option<Value> {
    exchange(stream, pending, TIMEOUT)
}

pub(super) fn exchange(
    stream: &mut UnixStream,
    mut pending: &[u8],
    timeout: Duration,
) -> Option<Value> {
    let deadline = Instant::now() + timeout;
    // Retry only unsent bytes, never the request, within the same deadline.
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
            return (response.get("v")?.as_u64()? == 1).then_some(response);
        }
    }
    None
}
