use super::*;
use retroflux_frontend::{Application, Platform, menu::Menu};
use std::io::{BufRead, BufReader, Write};

const TRIAL: &str = include_str!("../../tests/fixtures/power-trial-v1.jsonl");

fn read(stream: &UnixStream) -> String {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    line
}

#[test]
fn trial_drains_input_until_a_matching_wake_and_neutral_pad() {
    let (stream, mut server) = UnixStream::pair().unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut client = Some(
        Client::start(stream, false, move || {
            let _ = wake.send(());
        })
        .unwrap(),
    );
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    server
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    for (index, line) in TRIAL.split_inclusive('\n').enumerate() {
        if index % 2 == 0 {
            assert_eq!(read(&server), line);
        } else {
            server.write_all(line.as_bytes()).unwrap();
            if index >= 3 {
                wakes.recv_timeout(IO).unwrap();
                assert!(Client::service(&mut client, &mut host, true, || false).unwrap());
                assert!(host.inhibited());
            }
        }
    }
    assert!(Client::service(&mut client, &mut host, false, || true).unwrap());
    assert!(host.inhibited());
    assert!(Client::service(&mut client, &mut host, true, || true).unwrap());
    assert!(client.is_none() && !host.inhibited());
}

#[test]
fn button_trial_requires_quiet_before_deepening_and_allows_early_wake() {
    let transcript = include_str!("../../tests/fixtures/power-button-v1.jsonl");
    for deep in [false, true] {
        let (stream, mut server) = UnixStream::pair().unwrap();
        let (wake, wakes) = mpsc::channel();
        let mut client = Some(
            Client::start(stream, false, move || {
                let _ = wake.send(());
            })
            .unwrap(),
        );
        let mut host = Session::new(
            Application::new(Platform::Rg40xxV, Menu::default()),
            (640, 480),
            None,
            |_| unreachable!(),
        );
        server.set_read_timeout(Some(IO)).unwrap();
        for (index, line) in transcript.split_inclusive('\n').enumerate() {
            if !deep && matches!(index, 5 | 6) {
                continue;
            }
            if index % 2 == 0 {
                assert_eq!(read(&server), line);
            } else {
                server.write_all(line.as_bytes()).unwrap();
                if index >= 3 {
                    wakes.recv_timeout(IO).unwrap();
                    assert!(Client::service(&mut client, &mut host, true, || index == 7).unwrap());
                    assert_eq!(host.inhibited(), index != 7);
                }
            }
        }
        assert!(client.is_none());
    }
}

#[test]
fn live_power_keeps_the_same_session_across_standby_and_quick_wake() {
    let (stream, mut server) = UnixStream::pair().unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut client = Some(
        Client::start(stream, true, move || {
            let _ = wake.send(());
        })
        .unwrap(),
    );
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    server.set_read_timeout(Some(IO)).unwrap();
    for (index, line) in include_str!("../../tests/fixtures/power-live-v1.jsonl")
        .split_inclusive('\n')
        .enumerate()
    {
        if index % 2 == 0 {
            assert_eq!(read(&server), line);
        } else {
            server.write_all(line.as_bytes()).unwrap();
            if index > 1 {
                wakes.recv_timeout(IO).unwrap();
                assert!(Client::service(&mut client, &mut host, true, || true).unwrap());
                assert_eq!(host.inhibited(), matches!(index, 5 | 7 | 9 | 13));
            }
        }
    }
    assert!(client.is_some());
    server
        .write_all(b"{\"v\":1,\"op\":\"close\",\"id\":3}\n")
        .unwrap();
    wakes.recv_timeout(IO).unwrap();
    assert!(!Client::service(&mut client, &mut host, true, || false).unwrap());
    assert!(!host.inhibited());
}

#[test]
fn failed_doze_never_allows_wake_or_a_second_stage() {
    for op in ["wake", "prepare", "close", "cancel"] {
        let (stream, mut server) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            server.set_read_timeout(Some(IO)).unwrap();
            for (index, line) in include_str!("../../tests/fixtures/power-button-v1.jsonl")
                .split_inclusive('\n')
                .take(4)
                .enumerate()
            {
                if index % 2 == 0 {
                    assert_eq!(read(&server), line);
                } else {
                    server.write_all(line.as_bytes()).unwrap();
                }
            }
            assert_eq!(read(&server).trim(), r#"{"v":1,"op":"failed","id":1}"#);
            writeln!(server, "{{\"v\":1,\"op\":\"{op}\",\"id\":1}}").unwrap();
        });
        let result = run(
            stream,
            false,
            |_, _| unreachable!(),
            |event| {
                match event {
                    Event::Prepare {
                        stage: Stage::Warm { disk: false },
                        reply,
                    } => {
                        let (tx, rx) = mpsc::channel();
                        tx.send(Err("conflict".into())).unwrap();
                        reply.send(Some((None, rx))).unwrap();
                    }
                    Event::Restore { user_wake: false } => assert_eq!(op, "cancel"),
                    _ => panic!("unsafe transition"),
                }
                Some(())
            },
        );
        assert_eq!(result.is_some(), op == "cancel");
        peer.join().unwrap();
    }
}

#[test]
fn lost_reply_stale_wake_or_close_in_place_of_prepare_never_restores_or_quits() {
    for response in [
        "",
        r#"{"v":1,"op":"wake","id":2}"#,
        r#"{"v":1,"op":"wake","id":1}"#,
        r#"{"v":1,"op":"close","id":1}"#,
    ] {
        let (stream, mut server) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            server.set_read_timeout(Some(IO)).unwrap();
            let mut lines = TRIAL.lines();
            assert_eq!(read(&server).trim(), lines.next().unwrap());
            writeln!(server, "{}", lines.next().unwrap().replace("tap", "idle")).unwrap();
            assert_eq!(read(&server).trim(), lines.next().unwrap());
            if !response.contains("close") {
                writeln!(server, "{}", lines.next().unwrap()).unwrap();
                assert_eq!(read(&server).trim(), r#"{"v":1,"op":"busy","id":1}"#);
            }
            if !response.is_empty() {
                writeln!(server, "{response}").unwrap();
            }
        });
        let result = run(
            stream,
            false,
            |delay, idle| {
                assert!(idle && delay == Duration::from_secs(1));
                Some(Instant::now())
            },
            |event| {
                let Event::Prepare { reply, .. } = event else {
                    panic!("unexpected transition")
                };
                reply.send(None).unwrap();
                Some(())
            },
        );
        assert!(result.is_none());
        peer.join().unwrap();
    }
}

#[test]
fn idle_loses_to_a_new_press_even_after_the_timer_fires() {
    let (tx, events) = mpsc::sync_channel(2);
    let (input, _activity) = mpsc::sync_channel(1);
    let mut client = Some(Client {
        events,
        input,
        last_input: Instant::now(),
        restoring: None,
    });
    let (reply, barrier) = mpsc::sync_channel(1);
    tx.send(Event::Prepare {
        stage: Stage::Sleep {
            idle_since: Some(Instant::now() - Duration::from_secs(1)),
        },
        reply,
    })
    .unwrap();
    client.as_mut().unwrap().interaction();
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    assert!(Client::service(&mut client, &mut host, true, || true).unwrap());
    assert!(barrier.try_recv().unwrap().is_none());
    assert!(!host.inhibited());
    drop(tx);
    assert!(Client::service(&mut client, &mut host, true, || true).is_err());
}

#[test]
fn cancelled_busy_live_cycle_rearms_only_when_ready_and_neutral() {
    let (tx, events) = mpsc::sync_channel(1);
    let (input, _activity) = mpsc::sync_channel(1);
    let mut client = Some(Client {
        events,
        input,
        last_input: Instant::now(),
        restoring: None,
    });
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    let (ack, restored) = mpsc::sync_channel(1);
    tx.send(Event::RestoreLive {
        user_wake: false,
        ack,
    })
    .unwrap();
    for (ready, neutral) in [(false, true), (true, false)] {
        assert!(Client::service(&mut client, &mut host, ready, || neutral).unwrap());
        assert_eq!(restored.try_recv(), Err(mpsc::TryRecvError::Empty));
        assert!(client.as_ref().unwrap().waiting_for_release());
    }
    assert!(Client::service(&mut client, &mut host, true, || true).unwrap());
    assert_eq!(restored.try_recv(), Ok(()));
    assert!(!client.as_ref().unwrap().waiting_for_release());
}

#[test]
fn missing_controller_on_restore_fails_closed_instead_of_waiting_forever() {
    let (_tx, events) = mpsc::sync_channel(2);
    let (input, _activity) = mpsc::sync_channel(1);
    let mut client = Some(Client {
        events,
        input,
        last_input: Instant::now(),
        restoring: Some(Restoring {
            end: Instant::now(),
            user_wake: false,
            ack: None,
        }),
    });
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    host.prepare_sleep().unwrap();
    assert!(Client::service(&mut client, &mut host, true, || false).is_err());
    assert!(host.inhibited());
}

#[test]
fn missing_failed_blocked_or_late_checkpoints_are_not_prepared() {
    for result in [None, Some(Ok(())), Some(Err("save conflict".to_string()))] {
        let (reply, request) = mpsc::sync_channel(1);
        let (worker, barrier) = mpsc::channel();
        reply.send(Some((Some("library".into()), barrier))).unwrap();
        let mut deadline = Instant::now();
        if let Some(result) = result {
            if result.is_err() {
                deadline += IO;
            }
            worker.send(result).unwrap();
        }
        assert_eq!(outcome(request, deadline), ("failed", None));
    }
    let (reply, request) = mpsc::sync_channel(1);
    drop(reply);
    assert_eq!(outcome(request, Instant::now() + IO), ("failed", None));
}

#[test]
fn live_warnings_are_optional_and_acknowledged_without_drawing_or_sampling_input() {
    let (stream, mut server) = UnixStream::pair().unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut client = Some(
        Client::start(stream, false, move || {
            let _ = wake.send(());
        })
        .unwrap(),
    );
    let mut host = Session::new(
        Application::new(Platform::Rg40xxV, Menu::default()),
        (640, 480),
        None,
        |_| unreachable!(),
    );
    server.set_read_timeout(Some(IO)).unwrap();
    assert_eq!(read(&server).trim(), r#"{"v":1,"op":"hello"}"#);
    server
        .write_all(b"{\"v\":1,\"op\":\"watch-live\"}\n")
        .unwrap();
    let listening = r#"{"v":1,"op":"listening","id":1}"#;
    assert_eq!(read(&server).trim(), listening);
    for (metadata, redraw) in [
        ("", false),
        (r#", "low_battery":-1"#, false),
        (r#", "low_battery":25"#, false),
        (r#", "low_battery":256"#, false),
        (r#", "low_battery":4.5"#, false),
        (r#", "low_battery":"4""#, false),
        (r#", "shutdown_pending":true"#, false),
        (r#", "low_battery":6,"shutdown_pending":true"#, false),
        (r#", "low_battery":4,"shutdown_pending":null"#, false),
        (r#", "low_battery":4,"shutdown_pending":1"#, false),
        (r#", "low_battery":24"#, true),
        (r#", "low_battery":5,"shutdown_pending":false"#, true),
        (r#", "low_battery":5,"shutdown_pending":true"#, true),
        (r#", "low_battery":0,"shutdown_pending":true"#, true),
        ("", false),
    ] {
        host.dirty = false;
        writeln!(server, r#"{{"v":1,"op":"heartbeat","id":1{metadata}}}"#).unwrap();
        wakes.recv_timeout(IO).unwrap();
        assert!(Client::service(&mut client, &mut host, true, || unreachable!()).unwrap());
        assert_eq!(read(&server).trim(), listening);
        assert_eq!(host.dirty, redraw, "{metadata}");
        assert!(!host.inhibited());
    }

    // A displayed warning must not make the next checkpoint busy. Once
    // inhibited, even a decorated heartbeat is only a liveness check.
    for (op, expected) in [
        ("doze", "quiet"),
        ("prepare", "prepared"),
        ("heartbeat", "listening"),
    ] {
        host.dirty = false;
        writeln!(server, r#"{{"v":1,"op":"{op}","id":1,"low_battery":3}}"#).unwrap();
        wakes.recv_timeout(IO).unwrap();
        assert!(Client::service(&mut client, &mut host, true, || unreachable!()).unwrap());
        assert_eq!(
            read(&server).trim(),
            format!(r#"{{"v":1,"op":"{expected}","id":1}}"#)
        );
        assert!(host.inhibited());
        if op == "heartbeat" {
            assert!(!host.dirty);
        }
    }
}

#[test]
fn only_standalone_live_disk_doze_returns_a_library_hint_and_only_on_quiet() {
    for standalone in [true, false] {
        let (stream, mut server) = UnixStream::pair().unwrap();
        let (wake, wakes) = mpsc::channel();
        let mut client = Some(
            Client::start(stream, standalone, move || {
                let _ = wake.send(());
            })
            .unwrap(),
        );
        let mut app = Application::new(Platform::Rg40xxV, Menu::default());
        if standalone {
            app.require_resume_after_wake();
        }
        let mut host = Session::new(app, (640, 480), None, |_| unreachable!());
        server.set_read_timeout(Some(IO)).unwrap();
        for (i, line) in include_str!("../../tests/fixtures/power-live-v1.jsonl")
            .lines()
            .enumerate()
        {
            match i {
                5 => writeln!(server, r#"{{"v":1,"op":"doze","id":1,"disk":true}}"#).unwrap(),
                6 if standalone => {
                    let reply: serde_json::Value = serde_json::from_str(&read(&server)).unwrap();
                    assert_eq!(
                        reply,
                        serde_json::json!({"v":1,"op":"quiet","id":1,"sleep_resume":"library"})
                    );
                }
                13 => writeln!(server, r#"{{"v":1,"op":"doze","id":2,"disk":"true"}}"#).unwrap(),
                _ if i % 2 == 0 => assert_eq!(read(&server).trim(), line),
                _ => writeln!(server, "{line}").unwrap(),
            }
            if i > 1 && i % 2 == 1 {
                wakes.recv_timeout(IO).unwrap();
                assert!(Client::service(&mut client, &mut host, true, || true).unwrap());
            }
        }
    }
}

#[test]
fn live_close_while_inhibited_requires_durable_deep_preparation() {
    // Last client reply in the live transcript: quiet, prepared or listening.
    for (standalone, disk, last, busy, id, allowed) in [
        (true, true, 8, false, 1, true),
        (true, true, 10, false, 1, true),
        (true, true, 10, false, 2, false),
        (true, true, 6, false, 1, false),
        (true, true, 8, true, 1, false),
        (true, false, 8, false, 1, false),
        (false, true, 8, false, 1, false),
    ] {
        let (stream, mut server) = UnixStream::pair().unwrap();
        let (wake, wakes) = mpsc::channel();
        let mut client = Some(
            Client::start(stream, standalone, move || {
                let _ = wake.send(());
            })
            .unwrap(),
        );
        let mut app = Application::new(Platform::Rg40xxV, Menu::default());
        if standalone {
            app.require_resume_after_wake();
        }
        let mut host = Session::new(app, (640, 480), None, |_| unreachable!());
        server.set_read_timeout(Some(IO)).unwrap();
        for (i, line) in include_str!("../../tests/fixtures/power-live-v1.jsonl")
            .lines()
            .take(last + 1)
            .enumerate()
        {
            match i {
                5 if disk => {
                    writeln!(server, r#"{{"v":1,"op":"doze","id":1,"disk":true}}"#).unwrap()
                }
                6 if disk && standalone => assert_eq!(
                    read(&server).trim(),
                    r#"{"v":1,"op":"quiet","id":1,"sleep_resume":"library"}"#
                ),
                8 if busy => assert_eq!(read(&server).trim(), r#"{"v":1,"op":"busy","id":1}"#),
                _ if i % 2 == 0 => assert_eq!(read(&server).trim(), line),
                _ => writeln!(server, "{line}").unwrap(),
            }
            if i > 1 && i % 2 == 1 {
                wakes.recv_timeout(IO).unwrap();
                assert!(
                    Client::service(&mut client, &mut host, !(busy && i == 7), || unreachable!())
                        .unwrap()
                );
            }
        }
        host.dirty = false;
        writeln!(server, r#"{{"v":1,"op":"close","id":{id}}}"#).unwrap();
        wakes.recv_timeout(IO).unwrap();
        let result = Client::service(&mut client, &mut host, false, || unreachable!());
        if allowed {
            assert!(!result.unwrap());
        } else {
            assert!(result.is_err());
        }
        assert!(host.inhibited() && !host.dirty);
    }
}
