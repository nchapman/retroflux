use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Geometry, LoadConfig,
    LoadContent, NativeSession, Step, inspection::*,
};
use serde_json::Value as Json;
use std::process::Command;

struct Board;
impl Emulator for Board {
    const INFO: CoreInfo = CoreInfo {
        name: "sequencer",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    fn load(_: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        Ok(Self)
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 48000.,
        }
    }
    fn run_frame(&mut self, _: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        Ok(Step::Continue)
    }
}
impl InspectState for Board {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            components: vec![
                Component {
                    name: "main".into(),
                    clock: None,
                    features: vec![Feature::Instructions],
                },
                Component {
                    name: "dsp".into(),
                    clock: Some("local".into()),
                    features: vec![Feature::State, Feature::Mutations],
                },
            ],
            clocks: vec![Clock {
                name: "local".into(),
                ticks: 44,
                hz_numerator: 32000,
                hz_denominator: 1,
            }],
            inputs: vec![ExternalInput {
                name: "microphone".into(),
                source: Source::Recorded,
            }],
        }
    }
    fn inspect(&self, name: &str) -> Result<Sample, CoreError> {
        assert_eq!(name, "dsp");
        Ok(Sample::Current {
            fields: vec![
                Field {
                    name: "position".into(),
                    value: Value::Unsigned(u64::MAX),
                },
                Field {
                    name: "delta".into(),
                    value: Value::Signed(-5),
                },
            ],
        })
    }
}
fn capture() -> Report {
    NativeSession::<Board>::load(Content::None)
        .unwrap()
        .inspection("fixture", 0, &["dsp"])
        .unwrap()
}
fn query(report: &Report, component: Option<&str>, previous: Option<&Report>, code: i32) -> Json {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, data: &Report| {
        let path = dir.path().join(name);
        std::fs::write(&path, serde_json::to_vec(data).unwrap()).unwrap();
        path
    };
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_retroflux-lab"));
    cmd.arg(if component.is_some() {
        "inspect-state"
    } else {
        "capabilities"
    })
    .arg(file("current", report));
    if let Some(name) = component {
        cmd.args(["--component", name]);
    }
    if let Some(old) = previous {
        cmd.arg("--previous").arg(file("old", old));
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn discovery_does_not_read_devices_or_imply_every_component_supports_inspection() {
    let board = NativeSession::<Board>::load(Content::None).unwrap();
    let caps = board.inspection("fixture", 0, &[]).unwrap();
    assert!(caps.readings.is_empty());
    assert!(board.inspection("fixture", 0, &["main"]).is_err());
    assert!(board.inspection("fixture", 0, &["dsp", "dsp"]).is_err());
    let json = query(&capture(), None, None, 0);
    assert_eq!(json["capabilities"]["inputs"][0]["source"], "recorded");
    assert!(json.get("readings").is_none());
    query(&caps, Some("dsp"), None, 2);
}
#[test]
fn only_compare_current_samples_in_the_same_replay() {
    let old = capture();
    let mut current = old.clone();
    current.frame = 1;
    let Sample::Current { fields } = &mut current.readings[0].sample else {
        unreachable!()
    };
    fields[0].value = Value::Signed(1);
    let json = query(&current, Some("dsp"), Some(&old), 0);
    assert_eq!(json["changes"]["position"]["before"]["unsigned"], u64::MAX);
    assert_eq!(json["changes"]["position"]["after"]["signed"], 1);
    assert!(json["changes"].get("delta").is_none());
    current.domain = "another".into();
    query(&current, Some("dsp"), Some(&old), 2);
    current.domain = old.domain.clone();
    current.readings[0].sample = Sample::Materialized {
        through: 42,
        fields: vec![Field {
            name: "idle".into(),
            value: Value::Flag(false),
        }],
    };
    let json = query(&current, Some("dsp"), None, 0);
    assert_eq!(json["sample"]["through"], 42);
    assert_eq!(json["clock"]["ticks"], 44);
    query(&current, Some("dsp"), Some(&old), 2);
    current.capabilities.clocks[0].ticks = 41;
    query(&current, None, None, 2);
}
#[test]
fn malformed_declarations_and_ambiguous_samples_are_rejected() {
    let mut report = capture();
    report.capabilities.clocks[0].hz_denominator = 0;
    assert!(report.validate().is_err());
    report.capabilities.clocks.clear();
    assert!(report.validate().is_err());
    let mut duplicate = capture();
    let Sample::Current { fields } = &mut duplicate.readings[0].sample else {
        unreachable!()
    };
    fields.push(fields[0].clone());
    query(&duplicate, None, None, 2);
}
