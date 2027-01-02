use super::*;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::net::UnixDatagram;

fn fixture() -> [&'static str; 3] {
    include_str!("../../tests/fixtures/battery-v1.jsonl")
        .split_inclusive('\n')
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[allow(unsafe_code)]
fn make_inheritable(fd: RawFd) {
    // SAFETY: The test owns this live descriptor and only changes its flags.
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
}

fn pair() -> (Reader, UnixStream) {
    pair_with(None, None)
}

fn pair_with(brightness: Option<&str>, volume: Option<&str>) -> (Reader, UnixStream) {
    session_pair(brightness, volume, None)
}

fn session_pair(
    brightness: Option<&str>,
    volume: Option<&str>,
    labels: Option<(&OsStr, &OsStr)>,
) -> (Reader, UnixStream) {
    let (client, peer) = UnixStream::pair().unwrap();
    let fd = client.into_raw_fd();
    make_inheritable(fd);
    let reader = from_env(
        Some(OsStr::new(&fd.to_string())),
        brightness.map(OsStr::new),
        volume.map(OsStr::new),
        labels,
    )
    .unwrap();
    #[allow(unsafe_code)]
    // SAFETY: F_GETFD only inspects the descriptor now owned by the reader.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert_eq!(flags, libc::FD_CLOEXEC);
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    (reader, peer)
}

fn expect_request(peer: &mut UnixStream) {
    expect_line(peer, fixture()[0]);
}

fn expect_line(peer: &mut UnixStream, expected: &str) {
    let mut request = vec![0; expected.len()];
    peer.read_exact(&mut request).unwrap();
    assert_eq!(request, expected.as_bytes());
}

#[test]
fn absence_preserves_default_and_invalid_grants_never_take_ownership() {
    let granted = Some(OsStr::new("1"));
    let labels = Some((OsStr::new("Model"), OsStr::new("OS 2")));
    assert!(from_env(None, granted, granted, labels).is_none());
    let reject = |s: &str| {
        let reader = from_env(Some(OsStr::new(s)), granted, granted, labels).unwrap();
        assert!(reader.identity.is_none());
        assert!(!reader.has_speaker_volume);
        assert!(!reader.has_brightness);
        assert!(reader.connection.lock().unwrap().is_none());
    };
    for s in [
        "",
        "0",
        "1",
        "2",
        "-1",
        "+3",
        " 3",
        "2147483647",
        "2147483648",
    ] {
        reject(s);
    }
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    reject(&client.as_raw_fd().to_string()); // already CLOEXEC
    client.write_all(b"ok").unwrap();
    peer.read_exact(&mut [0; 2]).unwrap();
    let mut file = tempfile::tempfile().unwrap();
    make_inheritable(file.as_raw_fd());
    reject(&file.as_raw_fd().to_string());
    file.write_all(b"still owned").unwrap();
    let (datagram, _peer) = UnixDatagram::pair().unwrap();
    make_inheritable(datagram.as_raw_fd());
    reject(&datagram.as_raw_fd().to_string());
}

#[test]
fn verified_stream_accepts_bounded_labels_without_granting_control() {
    let labels = |model, os| Some((OsStr::new(model), OsStr::new(os)));
    let (reader, _) = session_pair(None, None, labels("Example Model", "Example OS 2"));
    assert_eq!(
        reader.identity,
        Some(("Example Model".into(), "Example OS 2".into()))
    );
    assert!(!reader.has_brightness && !reader.has_speaker_volume);
    assert!(pair().0.identity.is_none());
    for invalid in ["", "  ", "bad\nlabel", "\x1b", &"x".repeat(49)] {
        let (reader, _) = session_pair(Some("1"), None, labels("Model", invalid));
        assert!(reader.identity.is_none());
        assert!(reader.has_brightness);
    }
}

#[test]
fn pushed_readings_handle_fragmentation_coalescing_loss_and_recovery() {
    let (client, mut peer) = UnixStream::pair().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let feed = BatteryFeed::start(client, move |value| tx.send(value).unwrap()).unwrap();
    let [_, charging, absent] = fixture();
    let unplugged = charging.replace("true", "false");
    peer.write_all(&charging.as_bytes()[..3]).unwrap();
    peer.write_all(format!("{}{unplugged}{absent}{charging}", &charging[3..]).as_bytes())
        .unwrap();
    peer.shutdown(Shutdown::Write).unwrap();
    let sample = |charging| {
        Some(Battery {
            percent: 73,
            charging,
        })
    };
    for expected in [sample(true), sample(false), None, sample(true), None] {
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), expected);
    }
    drop(feed);
    assert!(rx.try_recv().is_err());
}

#[test]
fn push_limit_includes_the_required_newline() {
    let line = fixture()[1];
    let exact = format!("{line:>256}");
    assert!(next_battery(&mut exact.as_bytes()).unwrap().is_some());
    assert_eq!(next_battery(&mut format!(" {exact}").as_bytes()), None);
    assert_eq!(next_battery(&mut line.trim_end().as_bytes()), None);
}

#[test]
fn malformed_or_oversized_push_is_terminal_and_clears_charging() {
    for bad in [
        "{\"v\":2,\"battery\":null}\n".to_owned(),
        fixture()[1].replace("73", "101"),
        " ".repeat(256),
    ] {
        let (client, mut peer) = UnixStream::pair().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let _feed = BatteryFeed::start(client, move |v| tx.send(v).unwrap()).unwrap();
        let sample = fixture()[1];
        peer.write_all(format!("{sample}{bad}{sample}").as_bytes())
            .unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_some());
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }
}

#[test]
fn fixture_null_clears_the_reading_without_ending_the_session() {
    let (reader, mut peer) = pair();
    let server = std::thread::spawn(move || {
        let [_, sample, absent] = fixture();
        let mut extended =
            r#"{"v":1,"extra":true,"battery":{"percent":100,"charging":false,"other":1}}"#
                .to_owned();
        extended.push_str(&" ".repeat(255 - extended.len()));
        extended.push('\n');
        for line in [sample, absent, &extended] {
            expect_request(&mut peer);
            peer.write_all(&line.as_bytes()[..4]).unwrap();
            peer.write_all(&line.as_bytes()[4..]).unwrap();
        }
    });
    assert_eq!(
        reader.battery(),
        Some(Battery {
            percent: 73,
            charging: true
        })
    );
    assert_eq!(reader.battery(), None);
    assert_eq!(
        reader.battery(),
        Some(Battery {
            percent: 100,
            charging: false
        })
    );
    server.join().unwrap();
}

#[test]
fn bad_frames_or_eof_clear_the_sample_and_close_the_stream() {
    for line in [
        "not json\n",
        "[1,null]\n",
        "{\"v\":1,\"battery\":[73,true]}\n",
        "{\"v\":2,\"battery\":null}\n",
        "{\"v\":1}\n",
        "{\"v\":1,\"battery\":{\"percent\":101,\"charging\":true}}\n",
        "{\"v\":1,\"battery\":{\"percent\":0,\"charging\":1}}\n",
        fixture()[1].trim_end(),
        &" ".repeat(256),
        "",
    ] {
        let (reader, mut peer) = pair();
        peer.write_all(fixture()[1].as_bytes()).unwrap();
        assert!(reader.battery().is_some());
        expect_request(&mut peer);
        peer.write_all(line.as_bytes()).unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(reader.battery(), None);
        expect_request(&mut peer);
        assert_eq!(reader.battery(), None);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn silent_peer_times_out_and_cannot_supply_a_late_reply() {
    let (reader, mut peer) = pair();
    let start = Instant::now();
    assert_eq!(reader.battery(), None);
    assert!(start.elapsed() < Duration::from_secs(2));
    expect_request(&mut peer);
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    assert_eq!(reader.battery(), None);
}

fn brightness_fixture() -> [&'static str; 6] {
    include_str!("../../tests/fixtures/brightness-v1.jsonl")
        .split_inclusive('\n')
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[test]
fn live_brightness_is_independent_of_speaker_access() {
    let (live, _peer) = pair_with(Some("live"), None);
    assert!(live.has_brightness && live.live_brightness && !live.has_speaker_volume);
    let (library, _peer) = pair_with(Some("1"), Some("live"));
    assert!(library.has_brightness && !library.live_brightness && library.live_volume);
}

#[test]
fn brightness_requires_an_explicit_grant() {
    for flag in [None, Some("0"), Some("true"), Some("1 ")] {
        let (reader, mut peer) = pair_with(flag, Some("1"));
        assert!(!reader.has_brightness);
        assert_eq!(reader.brightness(Some(9)), None);
        peer.write_all(fixture()[1].as_bytes()).unwrap();
        assert!(reader.battery().is_some());
        expect_request(&mut peer);
    }
}

#[test]
fn brightness_exchanges_share_the_battery_connection_but_not_request_ids() {
    let (reader, mut peer) = pair_with(Some("1"), None);
    let battery = reader.clone();
    let server = std::thread::spawn(move || {
        let [get, initial, set, changed, refresh, unavailable] = brightness_fixture();
        let [power, sample, _] = fixture();
        for (request, response) in [
            (get, initial),
            (power, sample),
            (set, changed),
            (refresh, unavailable),
            (power, sample),
        ] {
            expect_line(&mut peer, request);
            peer.write_all(response.as_bytes()).unwrap();
        }
    });
    assert_eq!(reader.brightness(None), Some((10, 10)));
    assert_eq!(battery.battery().unwrap().percent, 73);
    assert_eq!(reader.brightness(Some(9)), Some((9, 10)));
    assert_eq!(reader.brightness(None), None);
    assert_eq!(battery.battery().unwrap().percent, 73);
    server.join().unwrap();
}

#[test]
fn bad_set_replies_never_reuse_the_last_level_or_retry_the_write() {
    let [get, initial, set, _, _, _] = brightness_fixture();
    for reply in [
        "{\"v\":1,\"id\":1,\"brightness\":{\"level\":9,\"max\":10}}\n",
        "{\"v\":1,\"id\":2,\"brightness\":{\"level\":10,\"max\":10}}\n",
        "{\"v\":1,\"id\":2,\"brightness\":{\"level\":9,\"max\":8}}\n",
        "{\"v\":1,\"id\":2,\"brightness\":{\"level\":9,\"max\":256}}\n",
        "{\"v\":1,\"id\":2}\n",
        "{\"v\":1,\"id\":2,\"brightness\":null}",
        "",
    ] {
        let (reader, mut peer) = pair_with(Some("1"), None);
        peer.write_all(initial.as_bytes()).unwrap();
        assert_eq!(reader.brightness(None), Some((10, 10)));
        expect_line(&mut peer, get);
        peer.write_all(reply.as_bytes()).unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(reader.brightness(Some(9)), None);
        expect_line(&mut peer, set);
        assert_eq!(reader.brightness(None), None);
        assert_eq!(reader.battery(), None);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn zero_level_requires_a_positive_maximum() {
    for (max, expected) in [(0, None), (10, Some((0, 10)))] {
        let (reader, mut peer) = pair_with(Some("1"), None);
        let reply = format!("{{\"v\":1,\"id\":1,\"brightness\":{{\"level\":0,\"max\":{max}}}}}\n");
        peer.write_all(reply.as_bytes()).unwrap();
        assert_eq!(reader.brightness(None), expected);
        expect_line(&mut peer, brightness_fixture()[0]);
    }
}

fn volume_fixture() -> [&'static str; 6] {
    include_str!("../../tests/fixtures/volume-v1.jsonl")
        .split_inclusive('\n')
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[test]
fn speaker_volume_requires_its_own_explicit_grant() {
    let (live, _) = pair_with(None, Some("live"));
    assert!(live.has_speaker_volume && live.live_volume);
    let (library, _) = pair_with(None, Some("1"));
    assert!(library.has_speaker_volume && !library.live_volume);
    let invalid = from_env(Some(OsStr::new("0")), None, Some(OsStr::new("live")), None).unwrap();
    assert!(!invalid.has_speaker_volume && !invalid.live_volume);
    for flag in [None, Some("0"), Some("true"), Some("1 ")] {
        let (reader, mut peer) = pair_with(Some("1"), flag);
        assert!(!reader.has_speaker_volume);
        assert_eq!(reader.speaker_volume(None), None);
        assert_eq!(reader.speaker_volume(Some(1)), None);
        peer.write_all(brightness_fixture()[1].as_bytes()).unwrap();
        assert_eq!(reader.brightness(None), Some((10, 10)));
        expect_line(&mut peer, brightness_fixture()[0]);
    }
}

#[test]
fn interleaved_controls_keep_independent_ids_and_muted_speaker_levels() {
    let (reader, mut peer) = pair_with(Some("1"), Some("1"));
    let volume = reader.clone();
    let server = std::thread::spawn(move || {
        let [get, initial, set, changed, refresh, unavailable] = volume_fixture();
        let [read, bright, dim, dimmed, _, _] = brightness_fixture();
        let [power, sample, _] = fixture();
        for (request, response) in [
            (get, initial),
            (read, bright),
            (power, sample),
            (set, changed),
            (refresh, unavailable),
            (dim, dimmed),
            (
                &get.replace("\"id\":1", "\"id\":4"),
                &initial
                    .replace("\"id\":1", "\"id\":4")
                    .replace("true", "false"),
            ),
        ] {
            expect_line(&mut peer, request);
            peer.write_all(response.as_bytes()).unwrap();
        }
    });
    assert_eq!(volume.speaker_volume(None), Some((0, 6, true)));
    assert_eq!(reader.brightness(None), Some((10, 10)));
    assert_eq!(reader.battery().unwrap().percent, 73);
    assert_eq!(volume.speaker_volume(Some(1)), Some((1, 6, true)));
    assert_eq!(volume.speaker_volume(None), None);
    assert_eq!(reader.brightness(Some(9)), Some((9, 10)));
    assert_eq!(volume.speaker_volume(None), Some((0, 6, false)));
    server.join().unwrap();
}

#[test]
fn invalid_volume_confirmations_retire_the_session_without_replay() {
    let [get, initial, set, changed, _, unavailable] = volume_fixture();
    for reply in [
        unavailable.to_owned(),
        changed.replace("speaker", "headphones"),
        changed.replace("\"output\":\"speaker\",", ""),
        changed.replace("\"level\":1", "\"level\":0"),
        changed.replace("\"max\":6", "\"max\":0"),
        changed.replace("\"max\":6", "\"max\":256"),
        changed.replace(",\"muted\":true", ""),
        changed.replace("true", "1"),
        changed.trim_end().to_owned(),
    ] {
        let (reader, mut peer) = pair_with(None, Some("1"));
        peer.write_all(initial.as_bytes()).unwrap();
        assert_eq!(reader.speaker_volume(None), Some((0, 6, true)));
        expect_line(&mut peer, get);
        peer.write_all(reply.as_bytes()).unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(reader.speaker_volume(Some(1)), None, "{reply}");
        expect_line(&mut peer, set);
        assert_eq!(reader.speaker_volume(None), None);
        assert_eq!(reader.battery(), None);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}
