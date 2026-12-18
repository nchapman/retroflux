use retroflux_core::Location;
use retroflux_trace::timeline::{Event, Header, Kind, Reader, Record, SCHEMA, Sink, Writer};
use serde_json::Value;
use std::process::Command;

#[test]
fn activity_is_local_to_one_component_and_outcomes_are_not_mutations() {
    use retroflux_trace::execution::{Action, Outcome};
    let make = |blocked: bool| {
        let mut writer = Writer::new(
            Vec::new(),
            &Header {
                schema: SCHEMA.into(),
                domain: "board".into(),
                clock: "master".into(),
                stream: "effects".into(),
                request_id: "test".into(),
                count: 5,
            },
        )
        .unwrap();
        let cpu = |action| Event::Execution {
            component: "cpu".into(),
            activity: 17,
            action,
        };
        for event in [
            cpu(Action::Begin {
                space: "program".into(),
                pc: 32,
            }),
            Event::Rate {
                component: "dsp".into(),
                hz_numerator: 1_000_000,
                hz_denominator: 3,
            },
            cpu(Action::Write {
                space: "data".into(),
                address: 20,
                value: 5,
                outcome: if blocked {
                    Outcome::Blocked
                } else {
                    Outcome::Deferred
                },
            }),
            Event::Execution {
                component: "dsp".into(),
                activity: 17,
                action: Action::Mutation {
                    location: Location {
                        region: "shared",
                        offset: 2,
                    }
                    .into(),
                    before: 0,
                    after: 5,
                },
            },
            cpu(Action::Retire {
                bytes: Some(vec![31, 88]),
            }),
        ] {
            writer
                .observe(&Record {
                    frame: 1,
                    ticks: 50,
                    event,
                })
                .unwrap();
        }
        writer.finish().unwrap()
    };
    let bytes = make(true);
    let json = report(
        &bytes,
        &make(false),
        &["--component", "dsp", "--activity", "17", "--at", "50"],
        1,
    );
    assert_eq!(json["first_difference"], 3);
    let history = json["reference"]["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["event"]["action"]["kind"], "mutation");
    let invalid = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("\"after\":5", "\"after\":0");
    report(&bytes, invalid.as_bytes(), &[], 2);
}

fn capture(bank: u64) -> Vec<u8> {
    let mut writer = Writer::new(
        Vec::new(),
        &Header {
            schema: SCHEMA.into(),
            domain: "test-machine".into(),
            clock: "ticks".into(),
            stream: "main".into(),
            request_id: format!("side-{bank}"),
            count: 4,
        },
    )
    .unwrap();
    for (ticks, event) in [
        (
            5,
            Event::Point {
                component: "video".into(),
                point: "vblank".into(),
            },
        ),
        (
            20,
            Event::Hardware {
                component: "controller".into(),
                event: "latched".into(),
                fields: [("buttons".to_string(), 42)].into(),
            },
        ),
        (
            20,
            Event::Bus {
                kind: Kind::Fetch,
                space: "main".into(),
                address: 0x20000,
                value: 3,
                location: Some(
                    Location {
                        region: "code",
                        offset: bank * 4096,
                    }
                    .into(),
                ),
            },
        ),
        (
            24,
            Event::Hardware {
                component: "clock".into(),
                event: "overflow".into(),
                fields: Default::default(),
            },
        ),
    ] {
        writer
            .observe(&Record {
                frame: 1,
                ticks,
                event,
            })
            .unwrap();
    }
    writer.finish().unwrap()
}

fn report(left: &[u8], right: &[u8], args: &[&str], code: i32) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let mut run = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    run.arg("timeline");
    for (side, data) in [("--reference", left), ("--candidate", right)] {
        let path = dir.path().join(side);
        std::fs::write(&path, data).unwrap();
        run.arg(side).arg(path);
    }
    let out = run.args(args).output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn query_is_bounded_but_never_hides_a_mapping_difference() {
    let a = capture(0);
    let b = capture(1);
    let result = report(&a, &b, &["--component", "controller", "--before", "0"], 1);
    assert_eq!(result["first_difference"], 3);
    assert_eq!(
        result["difference"]["candidate"]["event"]["location"]["offset"],
        4096
    );
    assert_eq!(
        result["reference"]["history"][0]["event"]["fields"]["buttons"],
        42
    );
    let result = report(&a, &b, &["--at", "24", "--before", "3"], 1);
    let history = result["reference"]["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["event"]["event"], "overflow");
    assert_eq!(report(&a, &a, &[], 0)["status"], "matched");
}

#[test]
fn malformed_tail_blocks_even_when_history_ends_earlier() {
    let a = capture(0);
    let b = String::from_utf8(capture(1)).unwrap();
    for bad in [
        b.trim_end().to_string(),
        format!("{b}x"),
        b.replace("\"ticks\":24", "\"ticks\":19"),
        b.replace("\"domain\":\"test-machine\"", "\"domain\":\"wrong\""),
    ] {
        assert_eq!(
            report(&a, bad.as_bytes(), &["--at", "5"], 2)["status"],
            "blocked"
        );
    }
}

#[test]
fn cannot_finish_a_short_or_poisoned_capture() {
    let a = capture(0);
    let mut reader = Reader::new(a.as_slice()).unwrap();
    let header = reader.header().clone();
    let mut writer = Writer::new(Vec::new(), &header).unwrap();
    assert!(Writer::new(Vec::new(), &header).unwrap().finish().is_err());
    let record = reader.next().unwrap().unwrap();
    writer.observe(&record).unwrap();
    assert!(
        writer
            .observe(&Record {
                frame: 0,
                ..record.clone()
            })
            .is_err()
    );
    assert!(writer.observe(&record).is_err());
    assert!(writer.finish().is_err());
}
