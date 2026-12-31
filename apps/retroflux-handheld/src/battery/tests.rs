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
    let (client, peer) = UnixStream::pair().unwrap();
    let fd = client.into_raw_fd();
    make_inheritable(fd);
    let reader = from_env(Some(OsStr::new(&fd.to_string()))).unwrap();
    #[allow(unsafe_code)]
    // SAFETY: F_GETFD only inspects the descriptor now owned by the reader.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert_eq!(flags, libc::FD_CLOEXEC);
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    (reader, peer)
}

fn expect_request(peer: &mut UnixStream) {
    let mut request = vec![0; fixture()[0].len()];
    peer.read_exact(&mut request).unwrap();
    assert_eq!(request, fixture()[0].as_bytes());
}

#[test]
fn absence_preserves_default_and_invalid_grants_never_take_ownership() {
    assert!(from_env(None).is_none());
    let reject = |s: &str| {
        let reader = from_env(Some(OsStr::new(s))).unwrap();
        assert!(reader.0.into_inner().unwrap().is_none());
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
        reader.read(),
        Some(Battery {
            percent: 73,
            charging: true
        })
    );
    assert_eq!(reader.read(), None);
    assert_eq!(
        reader.read(),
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
        assert!(reader.read().is_some());
        expect_request(&mut peer);
        peer.write_all(line.as_bytes()).unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert_eq!(reader.read(), None);
        expect_request(&mut peer);
        assert_eq!(reader.read(), None);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn silent_peer_times_out_and_cannot_supply_a_late_reply() {
    let (reader, mut peer) = pair();
    let start = Instant::now();
    assert_eq!(reader.read(), None);
    assert!(start.elapsed() < Duration::from_secs(2));
    expect_request(&mut peer);
    assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    assert_eq!(reader.read(), None);
}
